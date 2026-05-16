# Target features — `SimdCapabilities` + `host_simd_capabilities`

`axle_common::SimdCapabilities` — bitset of SIMD extensions supported by the host (or by the target in cross-compile).

## Shape

```rust
pub struct SimdCapabilities {
    pub sse2: bool,
    pub sse4_2: bool,
    pub avx: bool,
    pub avx2: bool,
    pub avx512f: bool,
    pub avx512bw: bool,
    pub neon: bool,         // ARM
    pub sve: bool,          // ARM scalable
    // ...
}
```

## Host detection

`host_simd_capabilities()` — detects current CPU's capabilities via:
- **x86 / x86-64**: `CPUID` instruction
- **ARM Linux**: `getauxval(AT_HWCAP)` + `getauxval(AT_HWCAP2)`
- **ARM macOS**: `sysctl` (Apple Silicon has NEON guaranteed)

## Sema usage

`AnalyzeOptions::with_simd_capabilities(caps)` to gate certain decisions:
- Vectorize width for auto hints
- Reject `f32x16` if AVX-512 absent (E0291 — not yet allocated)
- Adapt emitted code for the available subset

## Cross-compile

For cross-compile, user can specify target capabilities via `--target-features avx2,fma,bmi2`. If not specified, codegen uses host capabilities (not ideal for cross-compile but functional).

## See also

- [`auto-vectorize.md`](auto-vectorize.md) — how SimdCapabilities influences auto-vec
- [`vec-types.md`](vec-types.md) — types per capabilities
- `.claude/roadmap/remaining.md` §"Cross-compile" — target features open work
