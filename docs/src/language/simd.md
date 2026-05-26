# SIMD and auto-vectorisation

Axle's SIMD story has two surfaces : **annotations** that influence
how LLVM vectorises loops, and **target-feature detection** so the
compiler refuses widths the host can't run. There are no
user-writable vector types yet (`i8x16` exists internally and is
used by the stdlib's `HashMap`, but you can't declare a
`let v : i8x16 = …` in source today).

If you came here looking for SSE / AVX intrinsics, the
short answer is : write the loop in plain Axle, hint it with
`@vectorize`, and let LLVM's loop vectoriser do the work. The
hint is honoured at every optimisation level above `-O0`.

## Loop hints

Two annotations control how LLVM treats a loop's body. Both attach
to `for`, `while`, or `do-while` ; the parser rejects them anywhere
else.

### `@vectorize`

```axle
@vectorize
for (i of 0..n) {
    out[i] = a[i] + b[i];
}
```

Tells LLVM to **enable** the loop vectoriser on this loop. The
underlying `llvm.loop.vectorize.enable` metadata is attached to
the latch ; LLVM still picks the vector width based on the host's
SIMD level and the body's cost.

### `@vectorize(width: N)`

```axle
@vectorize(width: 8)
for (i of 0..n) {
    out[i] = a[i] * b[i];
}
```

Pins the vector width to `N` lanes. Sema rejects widths the host
can't honour at compile time (typed diagnostic, no silent fallback).
The rule is `N ≤ max_lanes(host)` :

| Host SIMD level | `max_lanes` |
|---|---|
| Baseline (SSE2 on x86_64, NEON on aarch64) | 4 |
| AVX2 | 8 |
| AVX-512F | 16 |
| No-SIMD embedded triple (`-sse,-sse2`) | 1 |

The compiler driver probes `TargetMachine::get_host_cpu_features()`
at startup, parses the LLVM feature string into a
`SimdCapabilities` struct (`has_sse2_or_neon`, `has_avx2`,
`has_avx512f`, `has_fma`), and sema reads it when validating each
`@vectorize(width: N)`. Cross-compilation against a non-host target
CPU isn't exposed as a user flag today — the host is the target.

### `@vectorize(disable)`

```axle
@vectorize(disable)
for (i of 0..n) {
    // Tight scalar dependency — vectorising would scatter through
    // memory more than it saves.
    state = mix(state, table[i]);
}
```

Forces `llvm.loop.vectorize.enable = false`. Useful when the
auto-vectoriser produces strided scatter / gather code that is
slower than the scalar form.

### `@unroll(N)`

```axle
@unroll(4)
for (i of 0..count) {
    accum = accum + values[i];
}
```

Pins the unroll factor to `N`. Lowers to `llvm.loop.unroll.count`.
`N` must be a positive integer literal.

## Heuristics without annotations

Even without an annotation, sema picks a loop directive from a
small set of recognisers (`analysis::loop_unroll`). The choice is
stamped on the loop and codegen attaches the matching `!llvm.loop`
metadata at the latch :

| `LoopUnrollDirective` | Pattern that triggers it | What codegen emits |
|---|---|---|
| `Inherit` (default) | nothing recognised | no `!llvm.loop` attached — LLVM's UnrollPass decides freely |
| `Source(VectorizeHint)` | user wrote `@vectorize` / `@unroll` | absolute priority over the heuristic ones below |
| `Disable` | small-trip outer of a nested pair | `!llvm.loop.unroll.disable` — keep the outer loop scalar so the inner one gets the full budget |
| `Boost(N)` | non-affine indexed read (`arr[hash(i) % M]`) | higher `!llvm.loop.unroll.count` than LLVM's default — more in-flight loads hide the cache miss latency |
| `Scatter` | strided scatter (`out[i * 2] = …`) | `vectorize.enable = false` + `unroll.disable` — vector scatter on x86 is slower than scalar |

If you spot the heuristic picking the wrong directive, override
with the matching `@vectorize` / `@unroll`.

## Target-feature detection

```axle
@vectorize(width: 16)
for (i of 0..n) { out[i] = a[i] + b[i]; }
```

Compiled on a host that only reports SSE2 features, the compiler
emits the equivalent of :

```
error[E0001]: @vectorize(width: 16) requires AVX-512F, host
              has SSE2 / NEON only
  ┌─ kernel.axle:3:1
3 │ @vectorize(width: 16)
  │ ^^^^^^^^^^^^^^^^^^^^^

  hint: drop the width annotation to let LLVM pick the maximum
        the host supports, or rebuild on a host with AVX-512F.
```

The four `SimdCapabilities` flags are derived once per compile
from the LLVM host probe ; the LSP / test harness path defaults
to `SimdCapabilities::baseline()` (SSE2 / NEON only) when no
target string is wired in.

## Manual SIMD intrinsics

A small set of `i8x16` builtins exists in codegen :
`simd_load_i8x16`, `simd_splat_i8x16`, `simd_eq_i8x16`,
`simd_movemask_i8x16`. They lower to portable LLVM-IR
(`load <16 x i8>` + lane-wise compares + bitcast-to-`i16` +
`zext` to `i32`).

These are used by the stdlib's `HashMap` SwissTable to scan 16
control bytes per probe. They are **not** user-writable today —
you can't declare `let v : i8x16 = …` in source ; the compiler
emits them only as part of stdlib-marked intrinsics.

A user-facing vector-type surface (`let v : i32x4 = …`,
`v.add(other)`, lane-extract, `.fma()` over f32/f64) is on the
roadmap but not in this release.

## What you can rely on today

- `@vectorize` / `@unroll` on any loop — honoured at `-O1` and up.
- Width validation against the target's SIMD level — no silent
  fallback to a slower path.
- Auto-vectorisation of array-fill, array-copy, and arithmetic
  loops the compiler recognises as memcpy/memset idioms (these
  lower to LLVM intrinsics directly, no vectoriser dance ; see
  [Under the hood / loop and idiom rewrites](../internals/loop-and-idiom-rewrites.md)).
- Stdlib hot paths (`HashMap` probes) use SIMD where it pays off.

## See also

- [Loop and idiom rewrites](../internals/loop-and-idiom-rewrites.md)
  — the `array_idioms` / `monotonic_break` rewrites that complement
  the LLVM vectoriser.
- [Annotations reference](./annotations.md) — every `@…`
  annotation the parser recognises.
