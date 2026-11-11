# game_numerics

Complex numerics and algorithmics of the kind a game engine runs per pixel or
per entity: polynomial trigonometry, ray marching, noise, matrix and
quaternion maths, lighting, image sampling, particle simulation, N-body,
Monte Carlo, grid path finding, tone mapping, probe lookups. The group answers
one question: is Axle-generated code slower than Rust, C and C++ on this kind
of work?

Every benchmark is a single file in four languages (`.axle`, `.c`, `.cpp`,
`.rs`) in its own directory, `tests/bench/game_numerics/<name>/<name>.<ext>`,
the layout of the other groups. Benchmarks are registered in
`tests/bench/manifest.json` (category `Game numerics`).

## Rules every mirror follows

- **One algorithm.** Same data structures, loop order, operation order,
  constants, float widths (f32 unless the name says f64), integer widths and
  wrapping. Hand-rolled helpers (`hash32`, `ifloor`, `clampi`, `lerp`, the heap,
  the polynomial kernels) are written out in each file, not taken from a
  library.
- **No libm call.** Transcendentals are polynomials in the program. The only
  library operation is `sqrt`, which IEEE-754 defines exactly, so every
  language returns the same bits. `floor` is `ifloor` (a truncating
  float-to-int conversion plus a correction). `pow` is a sqrt polynomial.
  `min` / `max` / `abs` are written as comparisons (NaN-semantics of the
  library versions differ between languages).
- **Inputs from an integer hash** (`lowbias32`: xorshift-multiply). All
  randomness is explicit; the PCG32 generator in `pcg_montecarlo` is spelled
  out. Float literals that feed an f32 are rounded the same way everywhere
  (decimal -> f64 -> f32: `(c as f32)` in Axle, `(float)(c)` in C/C++,
  `c_f64 as f32` in Rust).
- **Wrapping integers.** u32/u64 arithmetic wraps (Axle's rule; `wrapping_*`
  in Rust; unsigned in C). Signed arithmetic never overflows in these
  programs.
- **No allocation in the timed loop**, no I/O but the final `println`. Arrays
  are heap arrays allocated once (`new T[n]`, `Vec`, `calloc`).
- **Idiom.** Axle uses `struct` methods and a `class` where state changes
  (`Pcg`, `Heap`); C/C++ use free functions on structs passed by value; Rust
  uses `impl` blocks on `Copy` structs. Indexing is checked in Axle and Rust and
  unchecked in C/C++ - that difference is part of what is measured.
- **No SIMD intrinsics, no fast-math, no `unsafe`.** The auto-vectoriser is
  free to do what it can; that is also measured.

## Checksum policy

Each program prints exactly one line of integers separated by single spaces.
Floating-point results are never printed as floats: each result is multiplied
by a power-of-two-ish scale, truncated to an integer and summed in i64 (or
counted), so the printed line does not depend on how a float prints.

All the maths is IEEE-754 round-to-nearest with a fixed operation order, so
**without fused multiply-add the four languages produce bit-identical
results**. With FMA the results differ in the last place and the printed sums
drift in the last digits (and in the chaotic simulations - `particles_grid`,
`nbody_f64` - further). Therefore:

- **Reference (strict) build, the one whose line must match exactly:**
  Axle at its default target (`-O 3`, no `--target-cpu`), and C/C++ with
  `-ffp-contract=off`. Rust never fuses. `-fno-math-errno` is also passed to
  C/C++ so that `sqrtf`/`sqrt` is a plain instruction and the loop can
  vectorise; Axle and Rust already lower `sqrt` that way. No `-ffast-math`.
- **Speed build**: add `-march=native` / `-C target-cpu=native` /
  `--target-cpu native`. Axle then emits `contract` on its float operations
  and LLVM fuses mul+add (it matches clang's `-ffp-contract=fast`, not
  `=on`); the printed line may differ from the reference in the trailing
  digits for the FMA-sensitive programs (everything except `ggx_brdf`,
  `pcg_montecarlo`, `astar_grid` and `hit_record`). That is expected, not a failure. For a
  like-for-like speed comparison either keep fusing off everywhere or on
  everywhere.
- `axle bench --compare cpp,rust` builds C++ with `-march=native` and clang's
  default `-ffp-contract=on`, and Rust with `-C target-cpu=native`, but Axle
  with the default target unless `--target-cpu native` is passed. It reports
  "variants produced different stdout" for the FMA-sensitive programs. The
  timings are fine to read; use the commands below to check the checksums.

Reference checksums (strict build, all four languages agree):

| benchmark | printed line |
|---|---|
| trig_poly | `8560371 56409335 27287055` |
| voxel_dda | `4183789 10597348634 105037542` |
| fbm_noise | `533478256886 59248` |
| mat4_chain | `226642877375 215975721416 610359297290 46` |
| quat_slerp | `2998290 5027090 2553007 -3415713` |
| sh9_irradiance | `7000000 46769111740 46480027929 49907000241` |
| ggx_brdf | `60546866 2376844374` |
| bicubic_sample | `122683683388 122684407405 263809` |
| particles_grid | `1348637 81999609 51191427 81496380 106503376` |
| nbody_f64 | `-219631 -446149 116694 80739030` |
| pcg_montecarlo | `235634459 235627749829 120006256708 50008250 49995490 49994463 49987168 50005918 50008711` |
| astar_grid | `395 141342 4276278 24066251 8790377665` |
| tonemap_srgb | `44438792254 115330500` |
| probe_trilinear | `82247563744 81881718998 82175008715` |
| display_compose | `334014160906800 12825059` |
| hit_record | `18146618 1469824420 626087554 45364799 613727572477578` |
| gap_dda | `1544536 1193690238745 43499228` |
| shaft_march | `8157954048 112377939288` |
| sparse_fill | `95180830741 60913536 977663 1023361` |

## The benchmarks

Each is sized to run roughly 0.4 to 1 s in optimised Axle on a modern desktop.

| benchmark | what it stresses |
|---|---|
| `trig_poly` | sin / cos / atan2 from Cephes minimax polynomials (Cody-Waite reduction by pi/2, Horner kernels, quadrant switch on the low bits, branch ladder in atan2): f32 multiply-add chains, float -> int truncation, guarded division. |
| `voxel_dda` | Amanatides-Woo ray march through a 64^3 `u8` grid: an indexed byte load per step (bounds check), three-way float compare ladder, integer cell stepping, guarded reciprocals, a sqrt per ray. |
| `fbm_noise` | 2D value-noise fBm, 5 octaves, over 1024^2 x 16 passes: integer hash -> f32 smoothstep/lerp, hand-written floor, a call tree (noise -> lattice -> hash) to inline. |
| `mat4_chain` | 4x4 f32 matrix products and point transforms, 64-byte structs by value, 192 multiplies per iteration in long dependent chains, a division per rotation. |
| `quat_slerp` | quaternion slerp/nlerp chains: 16-byte struct by value, sqrt + guarded division per normalise, polynomial atan2 and Taylor sin, a data-dependent slerp/nlerp branch. |
| `sh9_irradiance` | order-2 SH projection (rejection-sampled directions, f64 accumulators in a heap array) and irradiance evaluation: small-array loads/stores in the hot loop, f32 -> f64 widening, rejection loop. |
| `ggx_brdf` | Cook-Torrance GGX over 4096 hashed N/V/L triples x 16 roughnesses: dense f32 maths with several guarded divides, early-out branches, small-array loads. |
| `bicubic_sample` | bilinear + Catmull-Rom bicubic sampling of a 512^2 image with clamp-to-edge: 16 clamped indexed loads per sample - the bounds-check stress case. |
| `particles_grid` | 20000 spheres, semi-implicit Euler, counting-sort uniform grid rebuilt per step, 27-cell neighbour loops, impulse collisions: integer array churn, gathers, sqrt + divide per contact, store-to-load dependences. |
| `nbody_f64` | O(n^2) softened gravity, 1024 f64 bodies: f64 sqrt/divide throughput, struct-of-arrays bounds checks, a skip branch. |
| `pcg_montecarlo` | PCG32 driving four estimators: 64-bit multiply-add state, variable 32-bit rotate, u32 -> f64, f64 sqrt and divide, a tiny histogram array. |
| `astar_grid` | A* with a hand-rolled i64 binary heap (packed keys, lazy deletion) and BFS flood fills over a ring queue on a 512^2 grid: integer algorithmics, scattered array traffic, `class` with state in Axle. |
| `tonemap_srgb` | ACES tone map + sqrt-polynomial sRGB encode of a 12 MB HDR buffer, clamp, float -> u8: a vectorisable streaming kernel with a divide and three sqrts per channel. |
| `probe_trilinear` | trilinear lookups in a 48^3 RGB probe grid: 24 indexed gathers and 21 lerps per sample, i32 index arithmetic. |
| `display_compose` | the per-pixel display loop of a software renderer over 1024 x 512 x 40 passes: a 5-point sharpen clamped to the neighbours' range (nine stencil loads, bounds checks), a half-size bloom read at exactly 2x by carrying three columns along the row, vignette, a knee-gated desaturation divide, an interpolated 4097-entry tone table, an 8193-entry sRGB code table behind a two-segment index, an integer dither tile, shifts and ors into one word: float -> int, table lookups, nine carried floats. |
| `hit_record` | a hot method returning an 18-field, 72-byte record by value (ray against a unit grid: three guarded reciprocals, nearest crossing, every field filled), stored whole into a field of long-lived state and read back for four fields; two call sites so it cannot fold into the loop; neither function inline-hinted: aggregate return ABI, record copy, store-to-load forwarding, a `class` with state written per call. |
| `gap_dda` | a voxel ray walk over a 128^3 world of 16^3 sections that skips empty space three ways (a whole empty section, the (2g+1)-cube of a gap field, or one Amanatides-Woo step): data-dependent branches, u8 and u16 loads with bounds checks, float floors, a `class` whose section fields are written and reloaded. |
| `shaft_march` | a screen-space light-shaft march: a 24-step march per 8 x 8 block of a 1280 x 720 picture toward each of 400 sun positions, reading a prefiltered 160 x 90 sky-share picture bilinearly with a smoothstep border window and a carried geometric weight: clamped bilinear reads, float -> int, a branch on the window, a sqrt and two divides per march. |
| `sparse_fill` | interpolation of a sparse signal with a validity test over 1024 x 512 x 128 passes: a bilinear blend of the four surrounding samples restricted to the same plane id, else the heaviest compatible sample by distance from the eye (two sqrts), else zero; a 12-field struct by value to a helper, gathers, unpredictable branches. |

## Build and run

From this directory (Windows paths shown as the shell sees them; any
`clang`/`rustc`/`axle` on PATH works). `NAME` is the benchmark name.

Strict build (checksums must match the table above):

```sh
axle build -O 3 NAME/NAME.axle -o NAME_ax
clang   -O3 -ffp-contract=off -fno-math-errno NAME/NAME.c -o NAME_c
clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno NAME/NAME.cpp -o NAME_cpp
rustc   -C opt-level=3 NAME/NAME.rs -o NAME_rs
```

Speed build (same ISA everywhere; checksums may differ in the last digits for
FMA-sensitive programs, see above):

```sh
axle build -O 3 --target-cpu native NAME/NAME.axle -o NAME_ax
clang   -O3 -march=native -ffp-contract=off -fno-math-errno NAME/NAME.c -o NAME_c
clang++ -O3 -std=c++17 -march=native -ffp-contract=off -fno-math-errno NAME/NAME.cpp -o NAME_cpp
rustc   -C opt-level=3 -C target-cpu=native NAME/NAME.rs -o NAME_rs
```

Note that Axle's `--target-cpu native` fuses mul+add while the C/C++/Rust
lines above do not; for a fused-everywhere comparison build C/C++ with
`-ffp-contract=fast` (this reproduces Axle's native checksums for all but
`mat4_chain`, `quat_slerp` and `sh9_irradiance`). Rust has no stable switch
for contraction.

With the harness:

```sh
axle bench tests/bench/game_numerics/NAME/NAME.axle -O 3 --target-cpu native --compare cpp,rust --pin
```

(`--compare cpp,rust` finds `NAME.cpp` and `NAME.rs` next to the `.axle`; the
`.c` mirror is not run by the harness - build it by hand as above.)

## Things worth knowing when reading the numbers

- C and C++ are built with `-fno-math-errno`; without it clang keeps a libm
  fallback for `sqrtf`/`sqrt` and does not vectorise loops containing one
  (`tonemap_srgb` is 4x slower in C without it).
- `quat_slerp.axle` writes `len2` out by hand instead of calling
  `self.dot(self)` inside the struct method: that call fails LLVM verification
  in Axle 0.20.0 ("Call parameter type does not match function signature").
  The arithmetic is identical.
- On the machine this group was written on (Zen 5 with AVX-512),
  `rustc -C target-cpu=native` built `nbody_f64` about four times slower than
  the generic-x86-64 build; this is a rustc codegen effect, not an Axle one,
  and worth checking on the reader's machine.
