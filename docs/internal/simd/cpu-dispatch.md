# CPU multi-version dispatch — `axle_runtime::simd_dispatch`

**What.** The runtime that selects, once at startup, the kernel implementation of each wired SIMD operation for the CPU the program runs on.

**Why.** One binary must run well on machines with different vector units. Choosing the kernel at run time avoids shipping a separate binary per CPU level, and avoids a branch on every call.

**How.** `__axle_simd_init` probes the CPU, then writes one function pointer per shape into an atomic slot. Each call loads that pointer and jumps through it.

Cross-platform runtime that gives one Axle binary the best SIMD
implementation of `FMA` and the horizontal reductions (`sum` /
`max` / `min`) on every x86-64 host without per-call branching in
user code. The dispatch layer is x86-64-only: NEON / SVE have no
kernels, and every non-x86_64 host resolves to the baseline kernel.

## Layout

```
crates/4-runtime/axle_runtime/src/simd_dispatch/
├── mod.rs            — __axle_simd_init + module re-exports
├── cpu_features.rs   — cpuid probe + CpuLevel enum
├── fma.rs            — per-(elem, lanes) FMA kernels + trampolines
├── reduce.rs         — per-(elem, lanes, op) reduction kernels + trampolines
└── vmath.rs          — `sin` / `cos` over four `f32` lanes
```

Each kernel family is its own submodule: reading the FMA dispatch
doesn't drag in the reduce code, and reading the reduce code doesn't
drag in CPU probing.

## CPU level (`cpu_features.rs`)

```rust
pub enum CpuLevel { Baseline, V2, V3, V4 }
```

Implements the Red Hat / glibc `x86-64-v{1..4}` levels:

| Level | Features added on top of the previous tier |
|---|---|
| `Baseline` (= v1) | SSE2 — required by x86-64 itself |
| `V2` | SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT |
| `V3` | AVX, AVX2, FMA, BMI1, BMI2 |
| `V4` | AVX-512 F + BW + CD + DQ + VL |

`detect()` is `#[cfg(target_arch = "x86_64")]`. It reads `__cpuid` leaves `0`
(the highest basic leaf), `1` and `7` (sub-leaf 0, only when leaf 7 exists) and
`XCR0`, then hands the registers to the pure `level_of`:

- Leaf 1 ECX bits: SSSE3, SSE4.1, SSE4.2, POPCNT, FMA, AVX, and OSXSAVE.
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

On every non-x86_64 architecture `detect()` is a hard-coded
`Baseline` return. NEON-specific kernels would slot into the
`#[cfg]` arms here without touching the call boundary.

## Init lifecycle (`mod.rs`)

```rust
#[no_mangle]
pub extern "C" fn __axle_simd_init() {
    let level = cpu_features::detect();
    fma::install(level);
    reduce::install(level);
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
- Sema's `vector_builtins::make_vec_call` flips that flag the first
  time any `VectorBuiltin` HIR call is built. Binaries that never
  touch SIMD emit zero references to `__axle_simd_init`, paying
  zero cycles and zero static atomic stores at startup.
- `install` writes each dispatch slot with `Ordering::Release`; the
  per-shape trampolines load with `Ordering::Acquire`. The release
  store paired with the acquire load guarantees the kernel pointer is
  fully initialised before any trampoline jumps through it. Idempotent:
  a second call rewrites the same pointers with the same release
  ordering, so re-entry is safe (e.g. dlopen-style scenarios).

The CPU tier itself comes from `cpu_features::detect()`, which the runtime
calls once and caches in the dispatch slots.

Selection happens once, at startup. Each call afterwards is one load and one
indirect jump:

```text
 startup: __axle_simd_init()                 every call: generated IR
 ───────────────────────────                 ────────────────────────
 detect() -> CpuLevel                        call __axle_simd_fma_f32x8(a, b, c, out)
   ├─ fma::install(level)                         │
   │     FMA_F32X8 <- V3/V4 ? _v3 : baseline     ▼
   └─ reduce::install(level)                 trampoline
         SUM_F32X4 <- V3 ? sum_v3 : baseline     ├─ FMA_F32X8.load(Acquire)
         MAX_*, MIN_*  <- always baseline        ├─ null?  -> baseline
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
- The caller already allocates each operand in an entry-block
  `alloca` (the user's `let v : f32x8 = …;` lowers to one), so the
  spill is paid for by the source-level binding, not by the call
  boundary.

### Variants

Two variants per shape via the `define_fma_shape!` macro:

- **`<shape>_baseline`** — portable lane-by-lane loop of fused
  multiply-adds, `out[i] = a[i].mul_add(b[i], c[i])`. One rounding per
  lane on every host, so the result does not depend on the CPU: where the
  hardware has no FMA, each lane is a libm `fma` call, slower than a
  separate multiply and add but identical to what `_v3` and the
  `llvm.fma` lowering of the wider shapes produce.
- **`<shape>_v3`** — `#[target_feature(enable = "avx2,fma")]`. Emits
  one `_mm{,256}_fmadd_{ps,pd}` instruction directly (e.g.
  `vfmadd213ps ymm`). On non-x86_64 the `_v3` symbol aliases the
  baseline so the dispatch table is the same shape on every host.

`install(level)` writes `_v3` when `level ∈ {V3, V4}`, otherwise
writes the baseline. AVX-512 kernels are not built; see Limits / Uncabled.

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

## Reduction dispatch (`reduce.rs`)

Symbol family — built by `axle_common::abi::symbol::simd_reduce_symbol`
with `op_tag ∈ {"fadd", "fmax", "fmin"}`:

```
__axle_simd_reduce_fadd_<f32x4|f32x8|f64x2|f64x4>
__axle_simd_reduce_fmax_<f32x4|f32x8|f64x2|f64x4>
__axle_simd_reduce_fmin_<f32x4|f32x8|f64x2|f64x4>
```

### ABI

```rust
type ReduceFn = unsafe extern "C" fn(*const u8, *mut u8);
```

Two pointer arguments — `(in, out)`. `in` points at
`lanes × sizeof(elem)` bytes; `out` at one `elem`-sized cell.

### Variants

Per shape, the `define_reduce_shape!` macro declares three slots,
three trampolines, and three scalar baseline kernels:

- **`sum`** baseline — `acc = 0; for i in 0..lanes { acc += xs[i]; }`.
- **`max`** baseline — track the running maximum lane.
- **`min`** baseline — track the running minimum lane.

The V3 `sum` variants are declared separately in the
`#[cfg(target_arch = "x86_64")] mod x86_v3` submodule because the
AVX intrinsic sequences don't macro-out cleanly:

- `sum_f32x4_v3` — `target_feature(sse3)` → two `_mm_hadd_ps` rounds.
- `sum_f32x8_v3` — `target_feature(avx2)` → `_mm256_extractf128_ps` to fold the high half into the low half, then two `_mm_hadd_ps`.
- `sum_f64x2_v3` — `target_feature(sse3)` → single `_mm_hadd_pd`.
- `sum_f64x4_v3` — `target_feature(avx2)` → `_mm256_extractf128_pd` fold + `_mm_hadd_pd`.

The `sse3`-gated 128-bit variants are correct because `install`
only reaches them when the host is at least `V3` (which already
implies SSE3) — the per-fn `target_feature` annotation is the LLVM
contract, not a tighter probe.

`max` / `min` have no V3 variant — an AVX chain of `_mm_max_*`
collapses to the same throughput as the scalar loop on the four wired
shapes, so `install` always writes the baseline for these two
reductions.

### Floating-point determinism

FMA is deterministic across hosts: every kernel fuses each lane with a single
rounding, so `baseline` and `_v3` produce the same bits.

`sum` is **not** deterministic across CPU levels. The baseline adds the lanes
in order, starting from `0`:

```
f32x4:  (((0 + x0) + x1) + x2) + x3
```

The `_v3` variants add adjacent lanes first, and the 256-bit shapes fold their
halves together before that:

```
f32x4:  (x0 + x1) + (x2 + x3)
f32x8:  ((x0 + x4) + (x1 + x5)) + ((x2 + x6) + (x3 + x7))
f64x4:  (x0 + x2) + (x1 + x3)
```

A floating-point sum of the same input can therefore differ in its last bits
between a host that selects `_v3` (`V3` and `V4`) and one that selects the
baseline (`Baseline`, `V2`, and every non-x86_64 host). Integer reductions and
`max` / `min` are exact, so they are unaffected. The inline path has the same
freedom: `llvm.vector.reduce.fadd` is seeded with `0.0` there and LLVM picks
the association.

A program that needs one answer on every machine must not rely on the bits of
a vector `sum`.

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

pub fn simd_reduce_symbol(op_tag: &str, elem_tag: &str, lanes: u32) -> String {
    format!("__axle_simd_reduce_{}_{}x{}", op_tag, elem_tag, lanes)
}
```

- `elem_tag` always comes from `axle_hir_core::vector::VectorElem::name()` — no
  inline `"f32"` / `"f64"` string literals at the codegen call sites.
- `op_tag` comes from `axle_hir_core::vector::VectorOp::reduce_op_tag()` —
  returns `Some("fadd"/"fmax"/"fmin")` for the three reductions,
  `None` for everything else.
- The factories are the only place that knows the trampoline naming
  scheme. `axle_internal_lint`'s `inline-symbol-literal` rejects any
  `"__axle_simd_*"` literal in compiler crates.

## Codegen call shape

Per the `Fma` and `Sum` / `Max` / `Min` sections of [`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md):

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

Reductions follow the same pattern with one input + a scalar output
slot.

## Shapes NOT routed through the runtime

`RuntimeKernel::of(shape)`
(`axle_codegen_lowering::vector_builtins::runtime_kernel`) is the gate: a
typed enum of exactly the four float shapes below, `None` for any other.

| Variant | Shape | Kernel symbols |
|---|---|---|
| `F32x4` | `(F32, 4)` | `__axle_simd_fma_f32x4`, `__axle_simd_reduce_*_f32x4` |
| `F32x8` | `(F32, 8)` | `__axle_simd_fma_f32x8`, `__axle_simd_reduce_*_f32x8` |
| `F64x2` | `(F64, 2)` | `__axle_simd_fma_f64x2`, `__axle_simd_reduce_*_f64x2` |
| `F64x4` | `(F64, 4)` | `__axle_simd_fma_f64x4`, `__axle_simd_reduce_*_f64x4` |

A shape listed in the enum and missing from the runtime is a link error; the
reverse leaves a kernel nothing calls. A codegen test therefore holds the enum
equal to `axle_common::limits::SIMD_DISPATCH_SHAPES`, the one list the runtime's
`define_fma_shape!` / `define_reduce_shape!` registrations must match.

FMA is dispatched only when the compiled target has no FMA
(`RuntimeKernel::for_fma`): a target that already has it lowers the same
shapes to the inline `llvm.fma.*`, one instruction per vector, with no spill and
no indirect call. Reductions keep the runtime path on every target.

Every other shape, and every non-FMA / non-reduction op:

- `f32x16`, `f64x8`, integer FMA (E0718 — won't reach codegen),
  integer reductions — emit the inline `llvm.fma.*` /
  `llvm.vector.reduce.*` intrinsic. LLVM legalises per the
  compile-time `target-features` baseline.
- `Splat`, `LiteralConstruct`, `Load`, `Store`, `Select`,
  `Shuffle`, `Eq`, `Movemask` — pure LLVM vector IR ops with no
  CPU-specific dispatch (the SIMD instruction LLVM picks for
  `shufflevector` / `select` is target-feature-aware at compile
  time without runtime input).

Adding a new dispatched shape = one entry in `SIMD_DISPATCH_SHAPES` +
a `define_*_shape!` macro invocation in the runtime + (if the host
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

`crates/4-runtime/axle_runtime/src/simd_dispatch/{fma,reduce}.rs` carry
`#[cfg(test)]` blocks that:

- Verify each baseline kernel against a naive scalar reference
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

End to end, `tests/samples/compile_pass/simd/splat_fma_sum.axle` calls the
`f64x4` FMA and `sum`, which reach the trampolines because `f64x4` is in
`SIMD_DISPATCH_SHAPES`. The `fast_float_reduction` integration test
accepts either the inline `llvm.vector.reduce.fadd` or the
`__axle_simd_reduce_fadd_*` trampoline in the emitted IR.

> **Unverified:** the CPU level of the CI runner is not stated here, so this page does not say which kernel path CI exercises.

## See also

- [`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md) — codegen call shape for FMA and reductions
- [`target-features.md`](target-features.md) — `SimdCapabilities` (compile-time view) vs `CpuLevel` (runtime view)
- `docs/public/vectorisation/simd-cpu-dispatch.md` — user-facing book version of this page (shorter, no internal symbol names)

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| AVX-512 (`V4`) kernels | not built; `install` writes the `_v3` kernel for `V4` too | a third `#[target_feature(enable = "avx512f")]` variant in `fma.rs` and `reduce.rs`, with an extra arm in `install` |
| NEON and SVE kernels for non-x86_64 hosts | not built; every non-x86_64 host resolves to the baseline | the `#[cfg]` arms of `cpu_features::detect` and a per-arch variant in `fma.rs` and `reduce.rs` |
| A `V3` variant for `max` and `min` | not built, by design: an AVX chain collapses to the scalar loop's throughput on the four wired shapes | `reduce.rs`, if a measured case reverses the decision |
| Vector math beyond `sin` / `cos` on four `f32` lanes | not built: no `f64` shape, no eight-lane AVX2 variant, no `tan` / `exp` / `ln` / `pow` / `atan`, no kernel off x86-64 | `vmath.rs`, one body per shape, and a slot in `install` once a second level exists |
