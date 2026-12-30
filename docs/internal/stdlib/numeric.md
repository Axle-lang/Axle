# `std/numeric/*`

**What it is.** The math and random-number modules. **Why it matters.** Most numeric work is a method on the value, with no import. Only what has no receiver lives in a module. **How to use it.** Call the method on the value, or import the module and call its function by name, such as `math::hypot`.

```axle
use std::numeric::math;
use std::numeric::random::Random;

fn demo() : void {
    let a : f64 = (-2.0).abs().sqrt();      // methods, no import
    let h : f64 = math::hypot(3.0, 4.0);     // a free function of the module
    let r : i32 = Random::nextRangeI32(1, 7); // [1, 7), a die roll
}
```

## `std/numeric/math`

IEEE-754 scalar numerics. There is no state and no allocation. Apart from the checked magnitude, nothing throws. An operation that would mathematically fail, such as `sqrt` of a negative or `ln` of zero, follows IEEE 754 and returns `NaN` or `±∞`.

There is **no `Math` class**. The module is the archetype of the [surface convention](surface-convention.md): an operation about one value is a method on it, and only what has no receiver stays a free function of the module.

### The method surface

Each operation with a natural receiver resolves through the primitive-method tables (`axle_hir_core::tables::primitive_methods::NUMERIC_METHODS`) onto a top-level `__`-prefixed free function. The math ones are declared in this module; `toHex`, `toBin` and `toOct` are the text module's ([`text.md`](text.md)). The receiver's type decides the width, so one idea carries one name: `n.abs()` answers for `i32` and `i64` alike, and `x.abs()` for `f64`.

| Receiver | Methods | Result |
|---|---|---|
| `f64` | `sqrt` `cbrt` `pow` | `f64` |
| `f64` | `exp` `ln` `log2` `log10` | `f64` |
| `f64` | `sin` `cos` `tan` `asin` `acos` `atan` (radians) | `f64` |
| `f64` | `sinh` `cosh` `tanh` | `f64` |
| `f64` | `floor` `ceil` `trunc` | `f64` |
| `f64` | `round` (half away from zero) | `i64` |
| `f64` | `truncToInt` `floorToInt` `ceilToInt` | `i64` |
| `f64` | `abs` `sign` `min` `max` | `f64` |
| `f64` | `isNaN` `isFinite` `isInfinite` | `bool` |
| `f32` | the whole `f64` surface above, at the narrower width | `f32` / `i64` / `bool` |
| `i32` / `i64` | `abs` `min` `max` | same width |
| `i32` / `i64` | `absChecked` (throws `ArithmeticException` on the type's minimum) | same width |
| `i32` / `i64` | `toHex` `toBin` (`toOct` on `i32` only) | `string` |
| `u8` `u16` `u32` `u64` | `min` `max` | same width |
| `u8` `u16` `u32` `u64` | `toHex` `toBin` | `string` |

`f32` mirrors `f64` row for row, so that no width lacks an operation its neighbour has. Most `f32` functions delegate to their `f64` twin through the exact widening cast, `x as f64`, and narrow the result back. The exceptions are `round` and the three `*ToInt` methods, which stay in single precision (below).

`round` rounds half away from zero, through `libm::round`, and narrows to `i64`. `round` and the three `*ToInt` methods narrow through an `as i64` cast. That cast lowers to the saturating `fptosi.sat` intrinsic, so an out-of-range magnitude clamps and `NaN` maps to `0` rather than being undefined. The result is total.

The `f32` versions of those four do not widen.

- `floorToInt` and `ceilToInt` round with `libm::floorf` / `libm::ceilf` (the `FloorF32` / `CeilF32` intrinsic lowerings, `llvm.floor.f32` / `llvm.ceil.f32`).
- `round` rounds with `libm::roundf`.
- `truncToInt` is the cast alone.

The conversion then reads the `f32` itself (`fptosi.sat.i64.f32`). The widening is exact, so the results equal the `f64` path's for every input. What it cost was a `fpext` between the rounding and the conversion.

Guard: `tests/samples/compile_pass/numeric/f32_round_to_int_matches_f64.axle` pins the values, and `crates/6-tools/axle_cli/tests/integration/f32_round_to_int_ir.rs` pins the absence of the widening.

`min` and `max` on `f64` answer `b` when either operand is `NaN`. That is the comparison's answer, not a choice: `a < b` is false whenever a NaN is involved, so the fall-through returns `b`. The two argument orders are therefore not interchangeable.

On the unsigned widths, `min` and `max` compare with the **unsigned** ordering, selected from the
receiver's type. A `u64` above `i64::MAX` orders above every value.

The unsigned widths carry no `abs`: an unsigned value has no sign to strip, and a row that returned
its argument would be a method that lies.
`tests/samples/compile_pass/integers/unsigned_width_methods.axle` locks this, including the `u64`
case that a signed formatter would render negative.

`absChecked` throws `ArithmeticException` on the type's minimum, where the plain `abs` wraps. Like `abs`, it carries no width suffix, because the receiver's type decides.

### IEEE classification reads the encoding

`isNaN`, `isFinite` and `isInfinite` are stated on the bit pattern. That is a **correctness requirement**, not a speed trick.

Written in float arithmetic (`x != x` for a NaN, `(x - x) != 0.0` for an infinity), each predicate asks the FPU about values that `FpMode::Fast` tells LLVM do not exist.

Under `nnan` and `ninf` the compiler may fold both comparisons to `false`. A predicate whose whole job is to detect those values would then answer "no" for every input, and nothing would go red.

A classification written in float arithmetic is a bet on which relaxations never reach it. `@float(fast)` is a source annotation the user controls (see [`../codegen/optimization/metadata.md`](../codegen/optimization/metadata.md#fast-math-flags)).

Read from the encoding, there is no float instruction to carry such a flag. Clearing the sign bit orders the pattern space against the infinity pattern `0x7FF0000000000000`:

| Magnitude against the infinity pattern | Classification |
|---|---|
| below | finite |
| equal | an infinity |
| above | a NaN |

Each predicate is one mask and one comparison, with no branch and no NaN pre-exclusion step, because the ordering already separates the three cases. `__f64Magnitude` is the single reinterpret: a stack slot read back as `ptr<i64>` inside an `unsafe` block, the inverse of `__f64FromBits`. `sign` reads `__f64IsNaN` rather than a self-compare, for the same reason.

**The mechanism lives in `std/numeric/ieee`, at both widths.**

- The module carries `__f64Magnitude`, `__f64FromBits` and the three `f64` predicates, alongside their `f32` twins (`__f32Magnitude`, `__f32FromBits`, `__f32IsNaN`, `__f32IsFinite`, `__f32IsInfinite`), and the two infinity patterns they order against.
- The reinterpret, the mask and the ordering argument are the same at both widths, so they are written once. Split across the two widths, the argument would be restated per width, and a correction would land on one copy.
- `math.axle` reaches them with `use std::numeric::ieee::{…}`.
- The primitive-method surface reaches `__f64IsNaN` and `__f32IsNaN` by their Axle names, so the compiler side does not depend on which module declares them.

The two `*_INFINITY_BITS` constants are module-private. A `const` does not export across modules (E0756), so a caller reads the ordering through the predicates rather than against the pattern.

The sample `tests/samples/compile_pass/builtins/ieee_classification_reads_the_bits.axle` walks all five cases the three predicates separate: NaN, `+inf`, `-inf`, an ordinary value, and zero.

### The free functions

What has no single natural receiver stays a free function, reached as `math::…` after `use std::numeric::math;`.

| fn | sig | why not a method |
|---|---|---|
| `pi()` / `e()` / `tau()` | `() : f64` | a constant has no receiver |
| `atan2(y, x)` | `(f64, f64) : f64` | two arguments, neither the subject |
| `hypot(x, y)` | `(f64, f64) : f64` | the same |
| `sinCos(x)` | `(f64) : (f64, f64)` | a paired result, not an answer about `x` |
| `absF32(x)` | `(f32) : f32` | the free form of `x.abs()` on an `f32`, kept beside the method |
| `i32Min()` / `i32Max()` / `i64Min()` / `i64Max()` | `() : i32` / `() : i64` | a type's bound, not a value's |
| `u32Max()` / `u64Max()` | `() : u32` / `() : u64` | the same, for the unsigned widths |
| `f64Min()` / `f64Max()` | `() : f64` | the smallest positive normal, and the largest finite value |
| `f64PositiveInfinity()` / `f64NegativeInfinity()` / `f64NotANumber()` | `() : f64` | the special values, not a value's answer |

**An `f32` method computes in single precision.** Each transcendental of an `f32` (`sin`, `cos`,
`tan`, `asin`, `acos`, `atan`, `sinh`, `cosh`, `tanh`, `exp`, `ln`, `log2`, `log10`, `pow`, `cbrt`)
binds the `f`-suffixed libm routine (`sinf`, `powf`, …) declared in `std/ffi/libm`, not the `f64`
method between two conversions.

The result is the single-precision routine's, which can differ in its last bit from
`(x as f64).sin() as f32`. The symbols are listed in `axle_common::abi::libm_symbol::ERRNO_ONLY`, so
sema claims no memory effect for them and LLVM may merge or hoist the calls.

`sqrt`, `floor`, `ceil`, `trunc` and `abs` still go through the `f64` method: the operation is
exact, and LLVM narrows it back to one `f32` instruction.

The bounds are free functions rather than constants because Axle has no type-associated constant to hold them (see Limits).

They are free functions and not methods for a second reason. `a.min(b)` is the binary operation on two values, and a type's minimum is a different question that no particular value answers. A zero-argument `min` beside the binary one would be one word for two meanings. `math::i32Min()` cannot be mistaken for it, because a free function and a method are not reached the same way.

The special `f64` values are built from their exact IEEE bit patterns through `__f64FromBits`, imported from `std/numeric/ieee`.

### Implementation

Pure Axle. The transcendentals delegate to libm through the shared `std/ffi/libm` binding module (`use std::ffi::libm;`, with no inline externs; see [`README.md`](README.md#ffi-layering)). The rest have Axle bodies.

`check_facade_delegates.sh` is vacuously satisfied here. With no façade class, nothing could re-declare an `extern "C" fn` that its module already exposes.

## `std/numeric/random`

A process-wide xoshiro256** generator. It is seeded on first use from the OS CSPRNG (`getrandom`), and falls back to the wall clock. It is deliberately not the monotonic clock, which counts from boot: runs on one boot would read nearly the same value, and this seed keys the bucket order of `HashMap` and `HashSet`.

### Free functions

| fn | sig | range |
|---|---|---|
| `seed(s)` | `(i64) : void` | reseeds the shared stream |
| `nextI32` / `nextI64` | `() : i32` / `() : i64` | the full range of the type |
| `nextF64` | `() : f64` | `[0.0, 1.0)` |
| `nextBool` | `() : bool` | equal probability |
| `nextRangeI32(min, max)` / `nextRangeI64(min, max)` | `(i32, i32) : i32` / `(i64, i64) : i64` | `[min, max)`, half-open and uniform — a draw that would give one residue an extra chance is rejected and redrawn; `min` when `max <= min` |

### `class Random`

`Random` has no user-visible field, and it is one of the two classes the surface convention keeps, because it carries a **stream**. The process-wide generator's next value depends on every previous one. That is state between two calls, even though it lives process-wide rather than per instance. The class buys one thing: every call demonstrably reaches the one stream.

```axle
use std::numeric::random::Random;

fn roll() : i32 {
    Random::seed(42);                  // deterministic from here on
    return Random::nextRangeI32(1, 7);
}
```

Its methods have the same names as the free functions. Each one is a same-file pure-Axle delegation to the native free function, which `tools/watchdogs/check_facade_delegates.sh` holds in place.

## See also

- [`surface-convention.md`](surface-convention.md): why there is no `Math` class.
- [`text.md`](text.md): the radix and `f32` / `char` conversions that stay façades.
- [`core.md`](core.md): the bit helpers, the other half of the arithmetic surface.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Type-associated constants (`i32::MIN`, `f64::EPSILON`) | Not in the language. Type bounds are therefore free functions (`i32Min()`), which is a gap this module names rather than hides. | A type-associated constant in the language, after which the free functions above would become constants. |
