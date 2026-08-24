---
title: "Numeric and time"
description: "Math helpers, random numbers, dates and durations in Axle, backed by std/numeric and std/time — with practical, runnable snippets."
tags: ["numeric", "math", "random", "time"]
---

# Numeric and time

Math helpers, random numbers, dates and durations — backed by
`std/numeric` and `std/time`.

## Math basics

An operation *about* a number is a **method on that number** — no
`use` line, and the receiver's type picks the implementation:

```axle
let s : f64 = (2.0).sqrt();                      // 1.4142…
let p : f64 = (2.0).pow(10.0);                   // 1024.0
let c : f64 = (27.0).cbrt();                     // 3.0
let a : i32 = (-5).abs();                        // 5
```

What has no single natural receiver — a constant, a symmetric
two-argument operation, a type bound — is a free function of
`std/numeric/math`, reached module-qualified:

```axle
use std::numeric::math;

let pi : f64 = math::pi();                       // 3.141592653589793
let e  : f64 = math::e();                        // 2.718281828459045
let h  : f64 = math::hypot(3.0, 4.0);            // 5.0
let ang : f64 = math::atan2(1.0, 1.0);           // 0.7853… (45°)
```

The method surface, by receiver :

| Group | Receiver | Methods |
|---|---|---|
| Absolute | `i32`, `i64`, `f64` | `abs` (+ `absChecked` on `i32` / `i64`, which throws on the type's minimum) |
| Min / Max | `i32`, `i64`, `f64` | `min(other)`, `max(other)` |
| Powers / roots | `f64` | `sqrt`, `pow(exponent)`, `cbrt`, `exp` |
| Logs | `f64` | `ln`, `log2`, `log10` |
| Trig | `f64` | `sin`, `cos`, `tan`, `asin`, `acos`, `atan` |
| Hyperbolic | `f64` | `sinh`, `cosh`, `tanh` |
| Rounding (→ `f64`) | `f64` | `floor`, `ceil`, `trunc` |
| Rounding (→ `i64`) | `f64` | `round`, `truncToInt`, `floorToInt`, `ceilToInt` |
| Sign / classify | `f64` | `sign`, `isNaN`, `isInfinite`, `isFinite` |
| Rendering | `i32`, `i64`, `f64`, `bool` | `toString` (+ `toHex` / `toBin` on `i32` and `i64`, `toOct` on `i32`) |

The free-function surface, after `use std::numeric::math;` :

| Group | Functions |
|---|---|
| Constants | `pi()`, `e()`, `tau()` |
| Two-argument geometry | `atan2(y, x)`, `hypot(x, y)`, `sinCos(x)` |
| `f32` magnitude | `absF32(x)` — `f32` carries no method surface |
| Type bounds | `i32Min()` / `i32Max()`, `i64Min()` / `i64Max()`, `f64Min()` / `f64Max()`, `f64PositiveInfinity()`, `f64NegativeInfinity()`, `f64NotANumber()` |

`math::i32Max()` is the **bound** of the type; `a.max(b)` is the
binary operation. The two never collide — one is a free function, the
other a method.

### The receiver decides the width

`min` / `max` / `abs` resolve on the receiver's type, and an integer
literal is `i32` unless it overflows. A literal receiver therefore
picks the `i32` form and truncates a wider argument, with nothing
reported :

```axle
use std::numeric::math;

fn ceilingOf(x : i64) : i64 {
    let one : i64 = 1;
    return one.max(x);                           // i64 throughout
}
```

Type the receiver whenever the width matters. `(1).max(x)` compiles
too — as the `i32` operation, with `x` truncated into it.

### Integer absolute value, two flavours

```axle
fn magnitudes(n : i32) : i32 ! ArithmeticException {
    let a : i32 = n.abs();                       // wraps on the i32 minimum
    let b : i32 = n.absChecked();                // throws on the i32 minimum
    return a + b;
}
```

`abs()` of the minimum `i32` returns it unchanged (the
two's-complement edge case). `absChecked()` throws
`ArithmeticException` instead — use it when you can't tolerate
silent overflow. Both exist on `i64` with the same names.

## NaN / Infinity handling

```axle
let x : f64 = (-1.0).sqrt();                     // NaN

if (x.isNaN()) {
    // NaN propagates through every arithmetic op
}
if ((1000.0).exp().isInfinite()) { /* … */ }
```

A literal zero divisor (`0.0 / 0.0`, `1 / 0`) is rejected at
compile time, so NaN / Infinity enter a program through
operations like these rather than literal division.

NaN-aware code should always classify before comparing — `x == x`
is `false` for NaN, so the usual `==` operator can mislead.

### `sign(x)` is float-typed

```axle
let s : f64 = (-3.5).sign();                     // -1.0
let z : f64 = (0.0).sign();                      // 0.0
let n : f64 = (-1.0).sqrt().sign();              // NaN in, NaN out
```

The float result lets you fold the sign into computations without
a branch.

## Random numbers

```axle
use std::numeric::random::Random;

fn main() : i32 {
    Random::seed(42);                             // deterministic from here on

    let a : i32 = Random::nextI32();              // uniform i32
    let b : i64 = Random::nextI64();
    let f : f64 = Random::nextF64();              // [0.0, 1.0)
    let p : bool = Random::nextBool();

    let dice : i32 = Random::nextRangeI32(1, 7);  // [1, 7) — i.e. 1..6
    let big  : i64 = Random::nextRangeI64(0, 1000000);

    return dice;
}
```

All draws come from one **process-wide** xoshiro256\*\* stream —
`Random` is a static facade over it, and the module's free functions
(bind the module with `use std::numeric::random;` and call
`random::nextI64()`) reach the same stream. For deterministic tests,
`seed` it with a fixed value ; left unseeded, the stream seeds itself
from the monotonic clock on first use.

### Picking a random list element

```axle
use std::collections::ArrayList;

fn pickRandom(items : ArrayList<string>) : string
    ! IndexOutOfBoundsException
{
    if (items.isEmpty()) {
        throw IndexOutOfBoundsException("pickRandom: empty list");
    }
    let i : i32 = Random::nextRangeI32(0, items.size());
    return items.get(i) ?? "";          // in range — never null here
}
```

## Time — wall clock

`now` and `nanoTime` are in the prelude — bare names, no `use`:

```axle
let nowMs : i64 = now();                           // Unix epoch milliseconds
let nowNs : i64 = nanoTime();                      // monotonic nanoseconds — not wall-clock !
```

Use `now()` for "what's the date" and `nanoTime()`
for "how long did this take" — they're different counters with
different guarantees.

### Measuring elapsed time

```axle
fn timeIt() : i64 {
    let start : i64 = nanoTime();
    doWork();
    let end : i64 = nanoTime();
    return end - start;                           // nanoseconds elapsed
}
```

`nanoTime` is **monotonic** — never goes backward, immune to NTP
adjustments. Always use it for benchmarks.

## Dates — `LocalDateTime`

```axle
use std::time::datetime::LocalDateTime;

fn main() : i32 {
    let dt : LocalDateTime = LocalDateTime::now();
    let y  : i32 = dt.getYear();
    let m  : i32 = dt.getMonth();                 // 1..12
    let d  : i32 = dt.getDay();                   // 1..31
    let h  : i32 = dt.getHour();                  // 0..23

    return y;
}
```

### From a timestamp

```axle
let dt : LocalDateTime = LocalDateTime::fromMillis(1715342400000);
```

### Building explicitly

```axle
let dt : LocalDateTime = LocalDateTime::fromComponents(
    2026, 5, 10,                                  // year, month, day
    14, 23, 45                                    // hour, minute, second
);
```

### Formatting

```axle
use std::time::datetime;

let ms  : i64 = now();
let iso : string = datetime::formatIso8601(ms);   // "2026-05-10T14:23:45.123Z"
let d   : string = datetime::formatDate(ms);      // "2026-05-10"
let t   : string = datetime::formatTime(ms);      // "14:23:45"
let http: string = datetime::formatHttpDate(ms);  // "Sun, 10 May 2026 14:23:45 GMT"
```

### Parsing ISO-8601

```axle
fn parseTimestamp(s : string) : i64 ! ParseException {
    return datetime::parseIso8601(s);             // returns epoch millis
}
```

### Date arithmetic

A `LocalDateTime` is immutable — the `plus*` methods return a **new**
value, they don't mutate the receiver, so they chain:

```axle
use std::time::datetime::LocalDateTime;

let start : LocalDateTime = LocalDateTime::fromComponents(2026, 5, 10, 14, 0, 0);
let later : LocalDateTime = start.plusDays(3).plusHours(6);   // 2026-05-13 20:00
Console::println(later.formatIso());                          // "2026-05-13T20:00:00.000Z"
```

| Method | Effect (returns a new `LocalDateTime`) |
|---|---|
| `plusDays(n)` | add `n` days |
| `plusHours(n)` / `plusMinutes(n)` / `plusSeconds(n)` | add a time offset |
| `toMillis()` | epoch milliseconds for this instant |

To measure a span, subtract the two `toMillis()` values and convert the
raw millisecond delta with `std/time` — the module binds as
`use std::time;` (its free functions are top-level, not under a nested
`time::time`):

```axle
use std::time;

fn hoursBetween(a : LocalDateTime, b : LocalDateTime) : i64 {
    let deltaMs : i64 = b.toMillis() - a.toMillis();
    return time::durationToHours(deltaMs);        // truncated toward zero
}
```

`std/time` also builds durations from a unit, for adding to an epoch
timestamp without a `LocalDateTime`:

```axle
let twoHours : i64 = time::durationFromHours(2);  // 7_200_000 ms
let secs     : i64 = time::durationToSeconds(twoHours);   // 7200
```

| Function | Effect |
|---|---|
| `durationFromSeconds/Minutes/Hours(n)` | a duration of `n` units, in **milliseconds** |
| `durationToSeconds/Minutes/Hours(ms)` | a millisecond duration, in that unit |
| `instantPlusMillis(t, ms)` / `instantMinusMillis(t, ms)` | shift an epoch-millis instant |
| `instantUntil(start, end)` | millis from `start` to `end` |

## Decomposing an epoch timestamp

```axle
use std::time::datetime;

let ms : i64 = 1715342400000;
let y  : i32 = datetime::yearOf(ms);
let m  : i32 = datetime::monthOf(ms);
let d  : i32 = datetime::dayOf(ms);
let dow: i32 = datetime::dayOfWeek(ms);           // 0 = Sunday … 6 = Saturday
```

For one-off field extraction, the free fns are cheaper than
constructing a `LocalDateTime`.

## Durations / sleep

`sleep` is in the prelude too:

```axle
fn rateLimited() : void {
    doWork();
    sleep(1000);                                  // 1 second
}
```

`sleep(ms)` is millisecond-resolution. For sub-millisecond
delays use `nanoTime` busy-wait (rare ; usually a sign the
algorithm is wrong).

### Timeout pattern

```axle
fn pollUntil(deadlineMs : i64) : bool {
    while (now() < deadlineMs) {
        if (check()) { return true; }
        sleep(50);
    }
    return false;
}

fn main() : i32 {
    let startMs : i64 = now();
    let ok  : bool = pollUntil(startMs + 5000);   // 5-second deadline
    if (ok) { return 0; }
    return 1;
}
```

## Numeric conversions

```axle
let a : i32 = 42;
let b : i64 = a as i64;                          // widening — always safe
let c : f64 = a as f64;                          // i32 → f64 — exact for |a| < 2^53
let d : i32 = (3.9).truncToInt() as i32;         // 3 — truncate toward zero
let e : i32 = (-3.9).truncToInt() as i32;        // -3
```

`as` converts between integer widths and to `f64`, but **not** from a
float to an integer — that rounding decision must be explicit. Use
`truncToInt()` to truncate toward zero, or `round()` /
`floorToInt()` / `ceilToInt()` to round :

```axle
let t : i32 = (3.9).truncToInt() as i32;         // 3 — toward zero
let r : i64 = (3.5).round();                     // 4
let q : i64 = (2.5).round();                     // 3 — halves round away from zero
```

## Overflow semantics

| Type | Behaviour |
|---|---|
| `i32`, `i64` arithmetic | **wraps** silently on overflow (two's-complement) ; a constant-foldable overflow is rejected at compile time |
| `u32`, `u64` arithmetic | **wraps** the same way — `0 - 5` on a `u32` is `4294967291`, and `u32::MAX + 1` is `0` |
| mixing a signed and an unsigned operand | rejected at compile time (E0037) — write the cast that says which reading you meant |
| division by a **literal** zero | rejected at compile time |
| division by a runtime zero | aborts with a runtime error — guard the divisor yourself |
| `f64` arithmetic | follows IEEE-754 (`Infinity`, `NaN`) |
| `x.truncToInt()` for `x` outside `i64` range | saturates to the nearest representable `i64` |

```axle
fn add(a : i32, b : i32) : i32 {
    return a + b;
}

let x : i32 = add(2_147_483_647, 1);             // wraps to -2_147_483_648, no exception
```

If you need checked arithmetic, write the check yourself :

```axle
fn checkedAdd(a : i32, b : i32) : i32 ! ArithmeticException {
    let r : i32 = a + b;
    // Overflow iff signs of a and b match but differ from sign of r.
    if ((a > 0) == (b > 0) && (a > 0) != (r > 0)) {
        throw ArithmeticException("integer overflow");
    }
    return r;
}
```

## Patterns

### Clamping

```axle
fn clamp(x : f64, lo : f64, hi : f64) : f64 {
    return x.max(lo).min(hi);
}

let v : f64 = clamp(input, 0.0, 1.0);
```

### Modulo handling negatives

```axle
// Axle `%` is "remainder" — keeps the sign of the dividend.
let r : i32 = (-7) % 3;                          // -1, not 2

// True modulo (always non-negative for positive divisor) :
fn modPos(a : i32, n : i32) : i32 {
    let r : i32 = a % n;
    if (r < 0) { return r + n; }
    return r;
}
```

### Linear interpolation

```axle
fn lerp(a : f64, b : f64, t : f64) : f64 {
    return a + (b - a) * t;
}
```

### Power-of-two rounding

```axle
fn nextPow2(n : i32) : i32 {
    let p : i32 = 1;
    while (p < n) { p = p * 2; }
    return p;
}
```

## See also

- [`std/numeric` reference](../stdlib/reference/numeric_math.md)
- [`std/numeric/random` reference](../stdlib/reference/numeric_random.md)
- [`std/time/datetime` reference](../stdlib/reference/time_datetime.md)
- [`std/sys` reference](../stdlib/reference/sys.md) — `now`, `sleep`, `nanoTime`
- [Concept index](../language/concept-index.md) — every numeric / time concept cross-linked
