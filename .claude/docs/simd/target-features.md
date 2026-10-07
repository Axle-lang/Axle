# Target features — `SimdCapabilities` + `host_simd_capabilities`

`axle_common::SimdCapabilities` — coarse-grained snapshot of which SIMD lane widths the CPU the **compiler itself runs on** can actually execute, derived from the LLVM feature string the kernel's `machine::host_cpu()` returns. It describes the build machine, never the `--target` triple (see [§"Cross-compile"](#cross-compile)).

The feature string is a comma-separated list of `+feature` / `-feature` flags (e.g. `"+avx2,+sse4.2,+fma,-avx512f"`); `axle_common` parses it syntactically, so no consumer of the snapshot needs to reach LLVM for it — the kernel's `machine::host_cpu()` produces the string and everything downstream reads a `SimdCapabilities`.

## Shape

```rust
pub struct SimdCapabilities {
    /// SSE2 baseline (x86-64) / NEON (AArch64) — 128-bit lane shapes
    /// (`f32x4`, `i32x4`, …). True on every supported triple.
    pub has_sse2_or_neon: bool,
    /// AVX2 — unlocks 256-bit lane shapes (`f32x8`, `i32x8`, …).
    pub has_avx2: bool,
    /// AVX-512F — unlocks 512-bit lane shapes (`f32x16`, `i32x16`, …).
    /// Server / workstation x86_64 only.
    pub has_avx512f: bool,
    /// FMA — fused multiply-add (`vfmadd*` family). `auto_vectorize`
    /// reads it to decide whether `a * b + c` may be contracted into a
    /// fused form; the `a.fma(b, c)` builtin lowerers do not consult it.
    pub has_fma: bool,
}
```

`SimdCapabilities::baseline()` returns the permissive `has_sse2_or_neon: true` default; `SimdCapabilities::from_feature_string("+avx2,+fma,…")` parses an LLVM feature string.

## Host detection

`axle_codegen::host_simd_capabilities()` asks the kernel's `machine::host_cpu()` for the host CPU name and feature string and parses the second half, cached in a `OnceLock` so repeated invocations (test suite, LSP keystrokes, multi-file `axle build`) pay the LLVM scrape once per process.

## Sema usage

`AnalyzeOptions::simd_capabilities` (an `Option<SimdCapabilities>`) is set by the CLI from `host_simd_capabilities()`; LSP / test paths leave it as `None` and the analyses fall back to the permissive baseline. The value gates the `vectorize_width_unsupported` rejection (`axle_sema::error::msg::simd`, **E0292**) so the host's actual lane width drives the `@vectorize(width: N)` verdict.

## Cross-compile

The CLI always populates `simd_capabilities` from `host_simd_capabilities()` (`axle_cli::pipeline`), so the `@vectorize(width: N)` verdict is gated against the **build machine**, not the `--target` triple. A cross-compile therefore validates lane widths against the host's feature set; the `--target` triple does not feed the SIMD-capability gate.

## Compile-time vs runtime

`SimdCapabilities` is the **compile-time** view (what the build
machine supports, used by sema to gate annotations). The
**runtime** view — what the host CPU actually executes — lives in
`axle_runtime::simd_dispatch::cpu_features::CpuLevel` and is
discovered at process startup from `cpuid` **and** the `XCR0` state
the OS saves (a feature bit alone is not enough: an AVX instruction on
a host whose OS has that state off faults with `#UD` — see
[`cpu-dispatch.md`](cpu-dispatch.md#cpu-level-cpu_featuresrs)). The two views are
deliberately decoupled: a Baseline-compiled binary running on a V3
host still picks the V3 kernels through the runtime dispatch table
without recompilation.

One asymmetry is worth keeping in mind. The compile-time view is
**LLVM's answer, read back**: `SimdCapabilities` is parsed from the
feature string `machine::host_cpu()` returns, which is
`getHostCPUFeatures` — and that function performs its own OS-state
check before advertising AVX. The runtime probe is the **only** place
Axle reads the registers itself, and so the only one that had to learn
about `XCR0` on its own.

## See also

- [`cpu-dispatch.md`](cpu-dispatch.md) — the runtime side (`CpuLevel`, `__axle_simd_init`, trampoline ABI)
- [`auto-vectorize.md`](auto-vectorize.md) — how `SimdCapabilities` feeds the `@vectorize` decision
- [`vec-types.md`](vec-types.md) — which lane shapes each capability tier unlocks
