# `std/numeric/*`

## `std/numeric/math`

IEEE-754; constants exposed as zero-arg fns.

### Free functions

| fn | sig |
|---|---|
| `pi` / `e` / `tau` | `() : f64` |
| `absI32` / `absI64` | `(i32) : i32` / `(i64) : i64` |
| `absExactI32` (overflow-strict; raises on `i32::MIN`) | `(i32) : i32` |
| `absF32` / `absF64` | `(f32) : f32` / `(f64) : f64` |
| `minI32` / `maxI32` | `(i32, i32) : i32` |
| `minI64` / `maxI64` | `(i64, i64) : i64` |
| `minF64` / `maxF64` | `(f64, f64) : f64` |
| `pow` | `(base : f64, exp : f64) : f64` |
| `sqrt` / `cbrt` | `(f64) : f64` |
| `exp` (`e^x`) | `(f64) : f64` |
| `ln` / `log2` / `log10` | `(f64) : f64` |
| `hypot` | `(f64, f64) : f64` |
| `sin` / `cos` / `tan` / `asin` / `acos` / `atan` (radians) | `(f64) : f64` |
| `atan2` | `(y, x) : f64` |
| `sinh` / `cosh` / `tanh` | `(f64) : f64` |
| `floor` / `ceil` / `trunc` | `(f64) : f64` |
| `round` | `(f64) : i64` |
| `sign` | `(f64) : f64` |
| `isNaN` / `isInfinite` / `isFinite` | `(f64) : boolean` |

### `class Math` (static facade)

Same names as the free fns (`absExactI32` included). Methods route through the same FFI helpers.

## `std/numeric/random`

Process-wide xoshiro256** RNG; seeded from `nanoTime()` on first use.

### Free functions

| fn | sig |
|---|---|
| `seed(s)` | `(i64) : void` |
| `nextI32` / `nextI64` | `() : i32` / `() : i64` |
| `nextF64` (`[0.0, 1.0)`) | `() : f64` |
| `nextBool` | `() : boolean` |
| `nextRangeI32(min, max)` / `nextRangeI64(min, max)` | `(i32, i32) : i32` / `(i64, i64) : i64` |

### `class Random` (static facade)

Same method names as the free fns; routes through the same global stream.
