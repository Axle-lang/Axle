# Target features — `SimdCapabilities` + `host_simd_capabilities`

**What.** The SIMD lane widths the code a build emits can execute, as a small `SimdCapabilities` struct that sema reads when it plans a vector loop or checks a vector width, and that codegen reads when it picks between an inline instruction and a runtime kernel.

**Why.** A `@vectorize(width: N)` request, and every lane count `auto_vectorize` picks, is valid only when the emitted functions run on a CPU that has that register width. The answer must follow the target being emitted, not the machine doing the compiling.

**How.** The CPU name and feature string codegen stamps on each function are reduced to one `SimdCapabilities` value. The CLI hands that value to sema, and codegen carries the same value in its options.

```text
--target / --target-cpu / --target-features
          │
          ▼
 Compiler::effective_cpu_attrs: CPU name + feature string
 (explicit flags, else the host's under --target-cpu native, else the
  target's portable baseline) — stamped on every function
          │
          ▼
 Compiler::simd_capabilities
   = SimdCapabilities::from_target(arch, cpu, features)
          │
          ├─► sema:    AnalyzeOptions::simd_capabilities
          │            E0292 check, auto_vectorize lanes, FMA licence
          └─► codegen: CodegenOptions::simd
                       inline llvm.fma vs runtime kernel, vector-math widths
```

## Shape

```rust
pub struct SimdCapabilities {
    /// SSE2 baseline (x86-64) / NEON (AArch64) — 128-bit lane shapes.
    pub has_sse2_or_neon: bool,
    /// AVX2 — unlocks 256-bit lane shapes (`f32x8`, `i32x8`, …).
    pub has_avx2: bool,
    /// AVX-512F — unlocks 512-bit lane shapes (`f32x16`, `i32x16`, …).
    pub has_avx512f: bool,
    /// FMA — fused multiply-add (`vfmadd*` family).
    pub has_fma: bool,
    /// A wider level the build can switch to at run time.
    pub runtime_upgrade: RuntimeUpgrade,
}

pub enum RuntimeUpgrade {
    /// Nothing to switch to: the build is v3 already, names AVX2 and FMA, or
    /// is not x86-64.
    None,
    /// The x86-64 build is below v3; vector functions get an `x86-64-v3` copy,
    /// and a function holding a 512-bit vector an `x86-64-v4` one above it.
    X86V3,
}
```

`from_target` sets `runtime_upgrade` to `X86V3` on an x86-64 target whose code
does not enable both AVX2 and FMA, which is the default build. `baseline()`
leaves it at `None`, so a path that never asked for capabilities (tests, the
editor) gets no copy. What the copies are and who reads the field is in
[`multiversion.md`](multiversion.md).

| Member | Meaning |
|---|---|
| `baseline()` | the permissive default: `has_sse2_or_neon` set, nothing wider |
| `from_target(arch, cpu, features)` | the capabilities of the code emitted for a CPU name plus feature string |
| `from_feature_string("+avx2,+fma")` | parses a bare LLVM feature string |
| `max_lane_bits()` | the widest register the build executes: 128, 256 or 512 |
| `upgraded()` | what the body of the runtime upgrade executes: the `x86-64-v3` copy's capabilities (256 bits, FMA) when `runtime_upgrade` is `X86V3`, the build's own otherwise; `auto_vectorize` plans a v3 copy's loops with it ([`multiversion.md`](multiversion.md)) |
| `upgraded_v4()` | the same for the `x86-64-v4` copy (`X86_V4_CPU`): AVX-512F, 512 bits, FMA when `runtime_upgrade` is `X86V3`, the build's own otherwise |
| `max_f32_lanes()` | the widest `f32` lane count: 4, 8 or 16 |
| `supports_lane_width(n)` | `n <= max_f32_lanes()`. Sema's `@vectorize(width: N)` check compares `N` with `max_f32_lanes()` itself (`validate_vectorize_hint`) |

Who reads `has_fma`:

- `auto_vectorize` decides whether `a * b + c` may be contracted into a fused
  form.
- Codegen's `a.fma(b, c)` lowering (`RuntimeKernel::for_fma`) emits the inline
  `llvm.fma` when the target has FMA, and the runtime-dispatched kernel only
  for the shapes the runtime holds when it does not.

## How the value is built

`from_target` answers from the architecture, the CPU name and the feature
string, without asking LLVM:

1. **Starting set.** AArch64 always has NEON and FMA, whatever the CPU name. An
   x86-64 CPU name is looked up in the two tables of `axle_common`, below.
2. **Feature tokens.** The feature string is then applied on top, token by
   token, later tokens winning as in LLVM. Enabling a level enables what it
   is built on, and disabling one disables what needs it, the implication
   chain LLVM follows:

   | Token | Also sets |
   |---|---|
   | `+avx2`, `+avx512f`, `+fma` | the 128-bit baseline on |
   | `+avx512f` | AVX2 on |
   | `-avx2` | AVX-512F off |
   | `-sse`, `-sse2`, `-neon` | AVX2, AVX-512F and FMA off |

An unknown CPU name answers the architecture's baseline by design: it
under-vectorises and never licenses an instruction the target may lack.

### CPU names and their tiers

| CPU name | Table | Tier |
|---|---|---|
| names in `X86_AVX512_CPUS` (for example `x86-64-v4`, `skylake-avx512`) | `X86_AVX512_CPUS` | AVX2, FMA and AVX-512F |
| names in `X86_AVX2_FMA_CPUS` (for example `x86-64-v3`, `haswell`) | `X86_AVX2_FMA_CPUS` | AVX2 and FMA |
| any other name | none | `baseline()` |

A default build names the target's portable baseline CPU (`x86-64-v2` on
x86-64), which is in neither table, so it plans lanes for the 128-bit baseline.

## Host detection

`axle_codegen::host_simd_capabilities()` answers for the machine the compiler
runs on. It asks the kernel's `machine::host_cpu()` for the host feature
string, parses it with `from_feature_string`, and caches the result in a
`OnceLock`, so the LLVM query is paid once per process.

No build path calls it: a build asks `Compiler::simd_capabilities`, which
follows the emitted target. The host answer is the right one only for a
host-tuned build, which happens only with `--target-cpu native` **and** a
target that is the host; any other build gets the portable CPU of its
effective target, and sema must plan against that. A consumer that does not
emit code, the LSP, defaults to `baseline()` rather than paying for an LLVM
initialisation.

## Sema usage

`AnalyzeOptions::simd_capabilities` is a `SimdCapabilities`, never absent. The
CLI fills it from `PipelineOptions::simd_capabilities`, which builds the same
compiler the emit path uses. The value gates the `vectorize_width_unsupported`
rejection (`axle_sema_core::error::msg::simd`, **E0292**) and feeds
`auto_vectorize`.

Its default is `SimdCapabilities::baseline()`, held in one place, and it is what
a build with no flag resolves to. The LSP and the tests keep it: the editor
preset `AnalyzeOptions::for_lsp` does not set the field.

### The plan is recorded and checked

Sema writes the value it planned against on the program
(`HirProgram::planned_simd`, through `set_planned_simd`, before its first pass).
`Compiler::compile_module` then compares it with the capabilities of the build's
own target: `SimdCapabilities::covers` refuses a plan that relies on a lane
width or on FMA the target does not offer. A plan narrower than the target only
leaves speed unused and passes.

The providers (flags `--target`, `--target-cpu`, `--target-features`, the
manifest profile's `target-cpu` / `target-features`, `native`) all merge into one
`PipelineOptions` before either side reads it. The check is the net under a
driver that builds sema's options and the `Compiler` from two different
configurations: that mismatch is a diagnostic, not an illegal instruction.

## Cross-compile

The lane widths follow the **emitted target**, not the build machine. A
cross-compile to a narrower target therefore refuses an
`@vectorize(width: N)` the target cannot run, even on a wide build host.

`tests/samples/compile_pass/simd/auto_vectorize_lanes_follow_target.axle` and
the IR guard `crates/6-tools/axle_cli/tests/integration/simd_capabilities_from_target_ir.rs`
hold this: the lane width sema plans is the one the target executes, not the
one of the machine compiling.

## Compile-time vs runtime

`SimdCapabilities` is the **compile-time** view: what the emitted code is
allowed to use, read by sema to plan lanes and gate annotations and by codegen
to choose its lowering. The **runtime** view, what the host CPU executes, is
`axle_runtime::simd_dispatch::cpu_features::CpuLevel`. It is discovered at
process startup from `cpuid` **and** the `XCR0` state the OS saves. A feature
bit alone is not enough: an AVX instruction on a host whose OS has that state
off faults with `#UD` (see
[`cpu-dispatch.md`](cpu-dispatch.md#cpu-level-cpu_featuresrs)).

The two views are decoupled on purpose. A binary compiled for the baseline and
run on a V3 host still picks the V3 kernels through the runtime dispatch table,
without recompilation. It also enters the `x86-64-v3` copy of each vector
function, and on an AVX-512 host the `x86-64-v4` copy of each function holding a
512-bit vector, through the CPU-level byte the probe writes
([`multiversion.md`](multiversion.md)).

> **Unverified:** that LLVM's host feature query performs its own OS-state
> check before advertising AVX. This page does not depend on it: the runtime
> probe does its own `XCR0` check.

## See also

- [`cpu-dispatch.md`](cpu-dispatch.md) — the runtime side (`CpuLevel`, `__axle_simd_init`, trampoline ABI)
- [`auto-vectorize.md`](auto-vectorize.md) — how `SimdCapabilities` feeds lane choice and the `@vectorize` decision
- [`vec-types.md`](vec-types.md) — which lane shapes each capability tier unlocks

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A CPU name in neither table degrades to the baseline, so a wider CPU is planned narrow | not built; the tables list the names by hand | a new entry in `X86_AVX2_FMA_CPUS` or `X86_AVX512_CPUS` in `axle_common::target::features` |
| AArch64 tiers beyond `has_sse2_or_neon` (SVE, wider NEON shapes) | not built; the struct has no AArch64 field past the 128-bit baseline | a new field on `SimdCapabilities`, set by `from_target` for the AArch64 arm |
| Granular ISA queries (individual extensions beyond the four flags) | not built, by design: the struct is coarse | a direct `inkwell` `TargetMachine` query at the caller that needs it |
