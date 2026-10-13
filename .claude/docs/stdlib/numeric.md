# `std/numeric/*`

## `std/numeric/math`

IEEE-754 scalar numerics. No state, no allocation, and — apart from the
checked magnitude — nothing thrown: an operation that would mathematically
fail (`sqrt` of a negative, `ln` of zero) follows IEEE 754 and returns `NaN` /
`±∞`.

There is **no `Math` class**. The module is the archetype of the surface
convention ([`surface-convention.md`](surface-convention.md)): an operation
about one value is a method on it, and only what has no receiver to invent
stays a free function of the module.

### The method surface

Every operation with a natural receiver resolves through the primitive-method
tables (`axle_hir::primitive_methods::NUMERIC_METHODS`) onto a top-level
`__`-prefixed free function declared here. The receiver's type is what
disambiguates the width, so one idea carries one name: `n.abs()` answers for
`i32` and `i64` alike, and `x.abs()` for `f64`.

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
| `i32` / `i64` | `absChecked` (raises on the type's minimum) | same width |
| `i32` / `i64` | `toHex` `toBin` (`toOct` on `i32`) | `string` |
| `u8` `u16` `u32` `u64` | `min` `max` | same width |
| `u8` `u16` `u32` `u64` | `toHex` `toBin` | `string` |

`f32` mirrors `f64` row for row — a width must not be missing an operation its
neighbour has — and every `f32` function delegates to its `f64` twin through
the exact widening cast (`x as f64`, then narrow back). `min` / `max` on the
unsigned widths compare with the *unsigned* ordering (`ugt` / `ult`), selected
from the receiver's type, so a `u64` above `i64::MAX` orders above every value;
they carry no `abs` — a value with no sign has no magnitude to strip, and a row
returning its argument would be a method that lies
(`tests/samples/compile_pass/integers/unsigned_width_methods.axle` locks it,
including the `u64` case a signed formatter renders negative).

`round` and the three `*ToInt` narrow to `i64` through an `as i64` boundary
cast, which lowers via the saturating `fptosi.sat` intrinsic: an out-of-range
magnitude clamps and `NaN` maps to `0` rather than being undefined.

`min` / `max` on `f64` answer `b` when either operand is `NaN`. That is the
comparison's answer, not a choice: `a < b` is false whenever a NaN is
involved, so the fallthrough returns `b`. The two argument orders are not
interchangeable for a caller who cares.

`absChecked` throws `ArithmeticException` on the type's minimum, where the
plain `abs` wraps. It carries no width suffix, for the same reason `abs` does
not: the receiver's type is what disambiguates.

### IEEE classification reads the encoding

`isNaN` / `isFinite` / `isInfinite` are stated on the bit pattern, and that is
a **correctness requirement**, not a micro-optimisation.

Written in float arithmetic — `x != x` for a NaN, `(x - x) != 0.0` for an
infinity — each predicate asks the FPU about values that `FpMode::Fast` tells
LLVM do not exist. Under `nnan` / `ninf` the compiler is entitled to fold both
comparisons to `false`, and a predicate whose entire job is to detect those
values would then answer "no" for every input, with nothing going red. A
classification written in float arithmetic is a bet on which relaxations never
reach it, and `@float(fast)` is a source annotation the user controls
([`../codegen/optimization/metadata.md`](../codegen/optimization/metadata.md#fast-math-flags)).

Read off the encoding there is no float instruction to carry such a flag.
Clearing the sign bit orders the pattern space against the infinity pattern
(`0x7FF0000000000000`):

| Magnitude vs. the infinity pattern | Classification |
|---|---|
| below | finite |
| equal | an infinity |
| above | a NaN |

One mask and one comparison each — no branch, and no NaN pre-exclusion step,
because the ordering already separates them. `__f64Magnitude` is the single
reinterpret: a stack slot read back as `ptr<i64>` inside an `unsafe` block, the
inverse of `__f64FromBits`. `sign` reads `__f64IsNaN` rather than a
self-compare, for the same reason.

**The mechanism lives in `std/numeric/ieee`, at both widths.**

- The module carries `__f64Magnitude` / `__f64FromBits` and the three `f64`
  predicates alongside their `f32` twins (`__f32Magnitude`, `__f32FromBits`,
  `__f32IsNaN` / `__f32IsFinite` / `__f32IsInfinite`), plus the two infinity
  patterns they order against.
- The reinterpret, the mask and the ordering argument above are
  width-independent, so they are written once: split across the two widths,
  the argument is restated per width and a correction lands on one copy.
- `math.axle` reaches them with `use std::numeric::ieee::{…}`.
- The primitive-method surface reaches `__f64IsNaN` / `__f32IsNaN` and friends
  by Axle name, so which module declares them is not something the compiler
  side keys on.

The two `*_INFINITY_BITS` constants are module-private: a `const` does not
export across modules (E0756), and a caller reads the ordering through the
predicates rather than against the pattern.

Locked by
`tests/samples/compile_pass/builtins/ieee_classification_reads_the_bits.axle`,
which walks all five cases the three predicates separate (NaN, `+inf`, `-inf`,
an ordinary value, zero).

### The free functions

What has no single natural receiver stays a free function, reached as
`math::…` after `use std::numeric::math;`.

| fn | sig | why not a method |
|---|---|---|
| `pi()` / `e()` / `tau()` | `() : f64` | a constant has no receiver |
| `atan2(y, x)` | `(f64, f64) : f64` | two arguments, neither the subject |
| `hypot(x, y)` | `(f64, f64) : f64` | same |
| `sinCos(x)` | `(f64) : (f64, f64)` | a paired result, not an answer *about* `x` |
| `absF32(x)` | `(f32) : f32` | `f32` is not a receiver the dispatcher admits |
| `i32Min()` / `i32Max()` / `i64Min()` / `i64Max()` | `() : i32` / `: i64` | a type's bound, not a value's |
| `f64Min()` (smallest positive normal) / `f64Max()` (largest finite) | `() : f64` | same |
| `f64PositiveInfinity()` / `f64NegativeInfinity()` / `f64NotANumber()` | `() : f64` | same |

The bounds are **free functions and not constants** because Axle has no
type-associated constant to hold them. That is a language gap this module names
rather than hides.

They are free functions and not methods for a second reason, which the naming
makes visible: `a.min(b)` is the binary operation on two values, and a type's
minimum is a different question that no particular value answers. A
zero-argument `min` sitting beside the binary one would be one word for two
meanings; `math::i32Min()` cannot be mistaken for it, because a free function
and a method are not reached the same way.

The special `f64` values are materialised from their exact IEEE bit patterns
through `__f64FromBits`, imported from `std/numeric/ieee`.

### Implementation

Pure Axle. The transcendentals delegate to libm through the shared
`std/ffi/libm` binding module (`use std::ffi::libm;` — no inline externs, see
[`README.md`](README.md#ffi-layering)); the rest have Axle bodies.

`check_facade_delegates.sh` is vacuously satisfied here: with no façade class
there is nothing that could re-declare an `extern "C" fn` its module already
exposes.

## `std/numeric/random`

Process-wide xoshiro256** RNG, seeded on first use from the OS CSPRNG
(`getrandom`), falling back to the wall clock. Deliberately not the
monotonic clock, whose origin is set by the first read: a seed drawn from
it would be near-zero and near-constant across runs, and this seed keys
`HashMap` / `HashSet` bucket order.

### Free functions

| fn | sig |
|---|---|
| `seed(s)` | `(i64) : void` |
| `nextI32` / `nextI64` | `() : i32` / `() : i64` |
| `nextF64` (`[0.0, 1.0)`) | `() : f64` |
| `nextBool` | `() : bool` |
| `nextRangeI32(min, max)` / `nextRangeI64(min, max)` | `(i32, i32) : i32` / `(i64, i64) : i64` |

### `class Random`

A class with no user-visible field, and one of the two the surface convention
keeps: it carries a **stream**. The process-wide PRNG's next value depends on
every previous one, which is state between two calls even though it lives
process-wide rather than per-instance. What the class buys is that every call
demonstrably reaches the one stream.

Same method names as the free fns; each method is a same-file pure-Axle
delegation to the native free fn
(`tools/watchdogs/check_facade_delegates.sh`).

## See also

- [`surface-convention.md`](surface-convention.md) — why `Math` is not a class
- [`text.md`](text.md) — the radix and `f32` / `char` conversions that stay façades
