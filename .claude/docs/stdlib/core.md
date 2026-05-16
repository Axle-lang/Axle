# `std/core/*`

## `std/core/ascii`

All take a single codepoint as `i32`. Non-ASCII (≥ 128) → false.

| fn | sig |
|---|---|
| `isAscii` / `isAlpha` / `isDigit` / `isAlphanumeric` | `(i32) : boolean` |
| `isWhitespace` / `isUpper` / `isLower` | `(i32) : boolean` |
| `isPunctuation` / `isControl` / `isHexDigit` / `isPrintable` | `(i32) : boolean` |
| `toUpperAscii` / `toLowerAscii` | `(i32) : i32` |

## `std/core/bits`

| fn | sig |
|---|---|
| `popcount32` / `leadingZeros32` / `trailingZeros32` / `byteSwap32` / `bitReverse32` | `(i32) : i32` |
| `popcount64` / `leadingZeros64` / `trailingZeros64` | `(i64) : i32` |
| `byteSwap64` / `bitReverse64` | `(i64) : i64` |
| `rotateLeft32` / `rotateRight32` | `(x : i32, n : i32) : i32` |
| `rotateLeft64` / `rotateRight64` | `(x : i64, n : i32) : i64` |
| `isPowerOfTwo32` / `nextPowerOfTwo32` | `(i32) : boolean` / `(i32) : i32` |
| `isPowerOfTwo64` / `nextPowerOfTwo64` | `(i64) : boolean` / `(i64) : i64` |

## `std/core/checks`

| fn | sig | throws |
|---|---|---|
| `requireTrue(condition, message)` | `(boolean, string) : void` | `IllegalArgumentException` |
| `requireFalse(condition, message)` | `(boolean, string) : void` | `IllegalArgumentException` |
| `requirePositive(value, message)` | `(i64, string) : void` | `IllegalArgumentException` |
| `requireNonNegative(value, message)` | `(i64, string) : void` | `IllegalArgumentException` |
| `requireInRange(value, min, max, message)` | `(i64, i64, i64, string) : void` | `IllegalArgumentException` |
| `requireNonEmpty(s, message)` | `(string, string) : void` | `IllegalArgumentException` |
| `checkState(condition, message)` | `(boolean, string) : void` | `IllegalStateException` |
| `fail(message)` | `(string) : void` | `IllegalStateException` (never returns) |

## `std/core/util`

### `class Pair<A, B>`

Pure-Axle generic tuple — implementable end-to-end without FFI.

| Field | Type |
|---|---|
| `first` | `A` |
| `second` | `B` |

Method: `constructor(a: A, b: B)`.

### `class Optional<T>`

"Value or absent" wrapper. Lambda-driven `map` / `filter` / `ifPresent` deferred.

| Field | Type | Notes |
|---|---|---|
| `has` | `boolean` | |
| `value` | `T` | undefined when `has == false` |

| Method | Signature |
|---|---|
| `constructor(present, v)` | `(boolean, T) : Optional<T>` |
| `isPresent` / `isEmpty` | `() : boolean` |
| `orElse(fallback)` | `(T) : T` |

> ❌ Missing: `map(fn)`, `filter(fn)`, `ifPresent(fn)` — gated on lambdas.
