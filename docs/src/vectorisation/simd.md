---
title: "SIMD and auto-vectorisation"
description: "Axle's two SIMD surfaces: explicit vector types like f32x8 and i32x4 for manual lane control, and automatic vectorisation of ordinary loops."
tags: ["simd", "vectorisation", "performance", "vectors"]
---

# SIMD and auto-vectorisation

Axle has two complementary SIMD surfaces :

1. **Manual SIMD** via the `f32x8`, `i32x4`, … vector types — when
   you want to control lane operations explicitly (FMA, gather/scatter,
   masked blend, shuffle).
2. **Auto-vectorisation** of plain loops via `@vectorize` / `@unroll`
   annotations — when you want LLVM to find the lane parallelism
   itself.

Pick the first when you're writing the hot kernel (dot product,
matmul block, FIR filter) and the second when you have a normal
loop that should just go fast.

## Manual SIMD

### Vector types

Fixed-lane shapes named `<scalar>x<lanes>`, spanning four register
widths (64 / 128 / 256 / 512 bits) :

```text
// 64-bit
i8x8    i16x4   i32x2   f32x2

// 128-bit (universal x86-64 baseline, ARM NEON)
i8x16   i16x8   i32x4   i64x2   f32x4   f64x2

// 256-bit (AVX2 / SVE)
i8x32   i16x16  i32x8   i64x4   f32x8   f64x4

// 512-bit (AVX-512)
i8x64   i16x32  i32x16  i64x8   f32x16  f64x8
```

The lane scalar follows the usual `iN` / `fN` naming. Total bit-width
must be 64, 128, 256, or 512 — anything else is rejected at compile
time.

#### Unsigned lanes

Every integer shape also has an **unsigned twin** spelled with a `u`
lane (`u8x16`, `u16x8`, `u32x4`, `u64x2`, … at the same widths). An
unsigned shape is a distinct type from its signed counterpart and
selects the unsigned machine op where the two differ — `max` / `min`
lower to `umax` / `umin`, and `/` `%` to `udiv` / `urem`. Operations
that don't depend on signedness (`+`, `-`, `*`, `eq`, `movemask`,
`splat`, lane access) behave identically.

Axle has no unsigned *scalar* type, so an unsigned lane's scalar
surface is its signed-width counterpart — `u8x16.splat(x)` takes an
`i8`, and `v.lane(k)` on a `u32x4` returns an `i32` (the bit pattern;
the unsignedness lives on the vector, not the scalar). Signed and
unsigned shapes never mix implicitly: `u32x4 + i32x4` is rejected
(`E0001`).

### Construction

Either broadcast a single value across every lane :

```axle
let zero : f32x8 = f32x8.splat(0.0);
```

Or list every lane explicitly :

```axle
let v : f32x8 = f32x8(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0);
```

The literal-list constructor requires exactly `lanes` arguments,
each of the lane scalar type.

### Operations

The full method set. Two call shapes, by whether the op *produces* a
vector or *acts on* one:

**Producers** — receiver is the vector **type name** (`Tx<L>`):

| Method | Signature | Description |
|---|---|---|
| `Tx<L>.splat(v)` | `(elem) → Tx<L>` | broadcast scalar to every lane |
| `Tx<L>.load(buf, i)` | `(elem[]\|elem[N], int) → Tx<L>` | typed `<NxT>` load at `&buf[i]`, alignment 1 ; index is any integer width |
| `Tx<L>(v0, …)` | `(elem × L) → Tx<L>` | literal-list constructor — exactly `lanes` args |
| `Tx<L>.select(mask, a, b)` | `(iWxL, Tx<L>, Tx<L>) → Tx<L>` | masked blend — mask is the matching integer shape (`f32xN`→`i32xN`, `f64xN`→`i64xN`; an integer-lane vector is its own mask) |

**Instance methods** — receiver is the vector **value** (`v.method(…)`):

| Method | Signature | Description |
|---|---|---|
| `v.store(buf, i)` | `(elem[]\|elem[N], int) → void` | typed store at `&buf[i]`, alignment 1 ; index is any integer width |
| `a.fma(b, c)` | `(Tx<L>, Tx<L>) → Tx<L>` | fused multiply-add `a*b + c` ; float lanes only |
| `v.sum()` | `() → elem` | horizontal sum |
| `v.max()` / `v.min()` | `() → elem` | horizontal max / min (`smax`/`smin` on signed lanes, `umax`/`umin` on unsigned) |
| `v.shuffle(idx)` | `(i32[L]) → Tx<L>` | permute lanes by a compile-time index array — `idx` is an `i32[lanes]` literal list, each entry in `[0, 2·lanes)` (a two-input shuffle index space); an out-of-range entry is `E0716` |
| `a.eq(b)` | `(Tx<L>) → iWxL` | lane-wise equality — `-1` (all-bits-set) in matching lanes, `0` elsewhere, in the matching integer-mask shape |
| `v.movemask()` | `() → i32` | pack each lane's MSB into the low `lanes` bits of an `i32` ; integer lanes only (`E0718` on float lanes) |
| `v[k]` / `v.lane(k)` | `(const int) → elem` | extract lane `k` (`extractelement`) ; `k` is a literal const in `[0, lanes)` |
| `v.withLane(k, x)` | `(const int, elem) → Tx<L>` | non-destructive lane insert → new vector ; `k` const in `[0, lanes)`, `v` unchanged |

The split is the canonical surface: an op that acts on an existing
vector is only the value-receiver form. The type-name spelling of an
instance op (`f32x8.sum(v)`, `f32x8.store(buf, i, v)`, …) is rejected
with `E0714` — call it on the value instead.

The `eq` + `movemask` pair is the canonical SwissTable probe
shape :

```axle
// Locate any matching key in a 4-lane group with one branch.
let group : i32x4 = i32x4.load(keys, base);
let bits  : i32   = group.eq(target).movemask();
// `bits` is now a 4-bit set of matching lanes — feed it into a
// trailing-zero scan to read the matching slot.
```

Arithmetic operators `+`, `-`, `*`, `/`, `%` work directly between
two vectors of the same shape :

```axle
let c : f32x8 = a + b;       // elementwise add
let d : f32x8 = a * b;       // elementwise mul
let r : f32x8 = a % b;       // elementwise IEEE remainder
let q : i32x4 = u % v;       // signed integer remainder per lane
let w : u32x4 = m % n;       // unsigned integer remainder per lane
```

Both operands must have identical `(elem, lanes)` *and* signedness —
no implicit broadcasting, no signed/unsigned mixing. Use `.splat(...)`
to lift a scalar.

Lane-wise `/` and `%` carry the same divide-by-zero protection as
their scalar counterparts : if any lane's divisor is zero (or, for
*signed* integer lanes, a lane computes `INT_MIN / -1`), the program
aborts with a runtime error before the divide — exactly as a scalar
zero divisor would. Unsigned lanes are guarded on a zero divisor only
(`INT_MIN / -1` is not overflow for `udiv`/`urem`). A bad lane never
silently yields `±Inf` or a poison value :

```axle
let a : f64x4 = f64x4(1.0, 2.0, 3.0, 4.0);
let b : f64x4 = f64x4(2.0, 0.0, 2.0, 2.0);
let q : f64x4 = a / b;   // aborts: vector float division:
                         //         a lane divisor is zero
```

### A complete example

Dot product over `f64[8]` arrays via two AVX-shaped FMA chunks plus
a horizontal sum :

```axle
fn dot(a : f64[8], b : f64[8]) : f64 {
    let acc : f64x4 = f64x4.splat(0.0);

    let va0 : f64x4 = f64x4.load(a, 0);
    let vb0 : f64x4 = f64x4.load(b, 0);
    let acc1 : f64x4 = va0.fma(vb0, acc);

    let va1 : f64x4 = f64x4.load(a, 4);
    let vb1 : f64x4 = f64x4.load(b, 4);
    let acc2 : f64x4 = va1.fma(vb1, acc1);

    return acc2.sum();
}
```

This kernel compiles to two FMA instructions plus one horizontal
reduce on any host. On a CPU with AVX2 + FMA (Haswell and newer),
each FMA collapses to a single `vfmadd231pd` ; on older CPUs the
compiler falls back to `mulpd + addpd` automatically. **You don't
recompile or ship a different binary per CPU level** — the dispatch
happens at process startup based on the actual host capabilities.

### Reading scalars back out

A vector is opaque ; there are four ways to pull values into locals,
by intent :

| You want… | Approach | Cost |
|---|---|---|
| an aggregate (sum / max / min) | `v.sum()` | one horizontal reduction |
| every lane in locals | `v.store(buf, 0)` then `buf[k]` | one store + N loads (often elided) |
| one lane known at compile time | `v[k]` / `v.lane(k)` | one `extractelement` |
| the match pattern of a comparison | `m.movemask()` | one pack op |

```axle
let v : f64x4 = f64x4(10.0, 20.0, 30.0, 40.0);
let total : f64 = v.sum();   // 100.0  — aggregate
let third : f64 = v[2];      //  30.0  — one lane, no buffer
let w : f64x4 = v.withLane(2, 99.0);   // <10, 20, 99, 40>, v unchanged
```

### Errors you might see

| Code | Trigger |
|---|---|
| **E0714** | Unknown method on a vector type (`f32x8.frobnicate()`), or the type-name spelling of an instance op (`f32x8.sum(v)` instead of `v.sum()`). |
| **E0715** | Wrong number of arguments (`a.fma(b)` — `fma` takes two operands). |
| **E0716** | Argument type doesn't match the expected signature, or a lane index (`v[k]` / `lane` / `withLane`) is non-const or outside `[0, lanes)`. |
| **E0717** | Literal-list constructor with the wrong lane count (`f32x8(1.0, 2.0)`). |
| **E0718** | A float-only op (`fma`) on integer lanes, or an integer-only op (`movemask`) on float lanes. |

### Constraints

- **No implicit broadcasting.** `f64x4 + 1.0` is rejected ; use
  `f64x4.splat(1.0)` explicitly.
- **No implicit lane-shape conversion.** `f64x4 + f64x2` is rejected.
- **`f32` lane literals are awkward today.** Axle currently rejects
  implicit `f64 → f32` narrowing and has no `0.0f32` literal — float
  SIMD work is easiest in `f64xN` until the literal suffix lands.

## Auto-vectorisation

Simple element-wise loops vectorise with no annotation at all :

```axle
for (i of 0..n) {
    out[i] = a[i] * x + b[i];
}
```

A loop of this shape — same-index reads, loop-invariant scalars,
and `+` / `-` / `*` in the body — is rewritten by the compiler into
a vector main loop plus a scalar tail for the remainder,
guaranteed, independent of any optimiser cost model. Loops
containing `/` or `%` keep their scalar form (and their
per-element divisor checks).

For every other loop, the two annotations below attach to `for`,
`while`, or `do-while` and steer LLVM's own vectoriser. Both are
honoured at `-O1` and up.

### `@vectorize`

```axle
@vectorize
for (i of 0..n) {
    out[i] = a[i] + b[i];
}
```

Tells LLVM to enable the loop vectoriser on this loop. The vector
width is picked by LLVM based on the host's SIMD level and the
body's cost.

### `@vectorize(width: N)`

```axle
@vectorize(width: 8)
for (i of 0..n) {
    out[i] = a[i] * b[i];
}
```

Pins the vector width to `N` lanes. The compiler refuses widths the
host can't honour — a width above the target's maximum is rejected up
front with `E0292`, never silently downgraded to a slower path :

| Host SIMD level | `max_lanes` |
|---|---|
| Baseline (SSE2 on x86_64, NEON on aarch64) | 4 |
| AVX2 | 8 |
| AVX-512F | 16 |
| No-SIMD embedded triple | 1 |

### `@vectorize(disable)`

```axle
@vectorize(disable)
for (i of 0..n) {
    // Tight scalar dependency — vectorising would scatter through
    // memory more than it saves.
    state = mix(state, table[i]);
}
```

Forces the loop to stay scalar. Useful when the auto-vectoriser
produces strided scatter / gather code that is slower than the
plain form.

### `@unroll(N)`

```axle
@unroll(4)
for (i of 0..count) {
    accum = accum + values[i];
}
```

Pins the unroll factor to `N`. `N` must be a positive integer
literal.

## When to pick which

| You want to … | Use |
|---|---|
| Express a specific SIMD kernel (dot product, FFT butterfly, FIR tap) | **Manual SIMD** (`f64x4.fma`, etc.) |
| Run a normal `for` faster, trust the compiler | **`@vectorize`** |
| Avoid LLVM vectorising what you proved scalar | **`@vectorize(disable)`** |
| Trade code size for ILP on a small constant-trip loop | **`@unroll(N)`** |

Both surfaces compose : you can write an auto-vectorised loop that
calls a manual-SIMD helper, or use `@vectorize(disable)` on the
outer loop of a manually-vectorised kernel so the inner SIMD path
isn't disrupted.

## What you can rely on today

- Every vector method ships on every supported lane shape, except:
  `fma` is float-lane only (`E0718` on integer lanes), and `movemask`
  is integer-lane only (`E0718` on float lanes — float-lane support is
  deferred).
- A single binary adapts to the host CPU at startup — same `.exe`
  on a 2010 Westmere CPU, a 2015 Haswell, and a 2023 Zen 4.
- Compile errors surface the wrong-shape problem at the call site
  (typed `E0714`-`E0718` codes), never as a runtime crash.
- Auto-vectorisation honours `@vectorize` / `@unroll` at every
  optimisation level above `-O0`.

## See also

- [Annotations reference](./annotations.md) — every `@…`
  annotation the compiler recognises.
- [Memory model](../memory/memory.md) — the storage tiers vector
  buffers sit in.
- [SIMD CPU dispatch](./simd-cpu-dispatch.md)
  — how the runtime picks AVX2+FMA vs SSE2 at startup, with
  no per-call overhead.
- [Concept index](../language/concept-index.md) — every SIMD operation
  on one page.
