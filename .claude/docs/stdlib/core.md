# `std/core/*`

## `std/core/ascii`

All take a single codepoint as `i32`. Non-ASCII (≥ 128) → false.

| fn | sig |
|---|---|
| `isAscii` / `isAlpha` / `isDigit` / `isAlphanumeric` | `(i32) : bool` |
| `isWhitespace` / `isUpper` / `isLower` | `(i32) : bool` |
| `isPunctuation` / `isControl` / `isHexDigit` / `isPrintable` | `(i32) : bool` |
| `toUpperAscii` / `toLowerAscii` | `(i32) : i32` |

## `std/core/bits`

| fn | sig |
|---|---|
| `popcount32` / `leadingZeros32` / `trailingZeros32` / `byteSwap32` / `bitReverse32` | `(i32) : i32` |
| `popcount64` / `leadingZeros64` / `trailingZeros64` | `(i64) : i32` |
| `byteSwap64` / `bitReverse64` | `(i64) : i64` |
| `rotateLeft32` / `rotateRight32` | `(x : i32, n : i32) : i32` |
| `rotateLeft64` / `rotateRight64` | `(x : i64, n : i32) : i64` |
| `isPowerOfTwo32` / `nextPowerOfTwo32` | `(i32) : bool` / `(i32) : i32` |
| `isPowerOfTwo64` / `nextPowerOfTwo64` | `(i64) : bool` / `(i64) : i64` |

## `std/core/bytes`

Shared byte-level primitives for the pure-Axle stdlib — the low-level
toolbox the hand-rolled scanners / encoders / parsers (`version`, `url`,
`escape`, `csv`, `json`, `encoding`, …) reuse instead of rewriting the
same loop. Buffers are `libc_malloc` allocations addressed as a `ptr<i8>`;
`getByte` / `putByte` index it. A `string`'s bytes are read with the
`byteAt` builtin, bounded by `byteLength` — the **byte** count in octets —
while `length` counts **codepoints**, so a walk over bytes uses
`byteLength` and a walk over characters uses `length`. Single-character
classification and case / hex-digit conversion live in `std/core/ascii`.

The buffer travels as a pointer rather than an `i64` so every access keeps
the provenance of the allocation it came from: an address carried as an
integer forces `(buffer + offset) as ptr<i8>` at each access, and the
resulting `inttoptr` is a pointer alias analysis must treat as pointing
anywhere. `bytePtrFromAddr` is the single confined adapter, for the
routines whose scratch space is a stack `i32[N]` array — the one shape
that cannot decay to a pointer.

| fn | sig | role |
|---|---|---|
| `bytePtrFromAddr(addr)` | `(i64) : ptr<i8>` | the confined adapter from a raw address to an indexable byte pointer |
| `putByte(buffer, offset, value)` | `(ptr<i8>, i64, i32) : void` | scratch-buffer write |
| `getByte(buffer, offset)` | `(ptr<i8>, i64) : i32` | scratch-buffer read |
| `putStr(buffer, offset, lit)` | `(ptr<i8>, i64, string) : i64` | copy a literal's bytes; returns the next offset |
| `putStrLen(buffer, offset, lit, litLen)` | `(ptr<i8>, i64, string, i64) : i64` | as `putStr`, with the byte length supplied — skips the `strByteLen` call |
| `findByte(s, start, end, target)` | `(string, i64, i64, i32) : i64` | first index of `target` in `[start, end)`, −1 if absent |
| `rfindByte(s, start, end, target)` | `(string, i64, i64, i32) : i64` | last index, −1 if absent |
| `findFirstOf3(s, start, end, a, b, c)` | `(string, i64, i64, i32, i32, i32) : i64` | first index of any of three bytes |
| `bytesMatchAt(s, sub, subl, at)` | `(string, string, i64, i64) : bool` | substring byte-match at a position |
| `byteRangeCompare(a, aStart, aEnd, b, bStart, bEnd)` | `(…) : i32` | lexicographic compare of two byte ranges |
| `putUtf8(buffer, offset, codepoint)` | `(ptr<i8>, i64, i32) : i64` | UTF-8 encode a scalar; returns the next offset |
| `utf8Valid(buffer, len)` | `(ptr<i8>, i64) : bool` | strict UTF-8 validation |

## `std/core/checks`

| fn | sig | throws |
|---|---|---|
| `requireTrue(condition, message)` | `(bool, string) : void` | `IllegalArgumentException` |
| `requireFalse(condition, message)` | `(bool, string) : void` | `IllegalArgumentException` |
| `requirePositive(value, message)` | `(i64, string) : void` | `IllegalArgumentException` |
| `requireNonNegative(value, message)` | `(i64, string) : void` | `IllegalArgumentException` |
| `requireInRange(value, min, max, message)` | `(i64, i64, i64, string) : void` | `IllegalArgumentException` |
| `requireNonEmpty(s, message)` | `(string, string) : void` | `IllegalArgumentException` |
| `checkState(condition, message)` | `(bool, string) : void` | `IllegalStateException` |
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
| `has` | `bool` | |
| `value` | `T` | undefined when `has == false` |

| Method | Signature |
|---|---|
| `constructor(present, v)` | `(bool, T) : Optional<T>` |
| `isPresent` / `isEmpty` | `() : bool` |
| `orElse(fallback)` | `(T) : T` |

> ❌ Missing: `map(fn)`, `filter(fn)`, `ifPresent(fn)` — gated on lambdas.

## See also

- [`README.md`](README.md) — the stdlib surface index this module belongs to
- [`numeric.md`](numeric.md) — the arithmetic and conversion surface, which the
  `byte` / `bit` helpers here feed
- [`../codegen/pipeline/dispatch/routing.md`](../codegen/pipeline/dispatch/routing.md)
  — the bit intrinsics these wrappers call, and the one lowering they share
