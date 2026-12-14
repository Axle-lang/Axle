# `std/core/*`

**What it is.** Core helpers every program can reach: ASCII classification, bit-level arithmetic, byte-buffer primitives, precondition checks and small generic utilities. **Why it matters.** These are the building blocks the pure-Axle parsers and encoders are written in. **How to use it.** Import the module that matches the job, since a name's module says what it does.

```axle
use std::core::ascii;
use std::core::checks;
use std::core::util::Pair;

fn hexPair(text : string) : Pair<i32, i32> ! IllegalArgumentException {
    checks::requireNonEmpty(text, "hex text");
    return new Pair<i32, i32>(65, ascii::hexVal(70));
}
```

## `std/core/ascii`

Single-codepoint classification and case folding, over an `i32` codepoint. The predicates answer `false` for every codepoint at or above 128. The two case-folding functions pass non-ASCII codepoints through unchanged.

| fn | sig |
|---|---|
| `isAscii` / `isAlpha` / `isDigit` / `isAlphanumeric` | `(i32) : bool` |
| `isWhitespace` / `isUpper` / `isLower` | `(i32) : bool` |
| `isPunctuation` / `isControl` / `isHexDigit` / `isPrintable` | `(i32) : bool` |
| `toUpperAscii` / `toLowerAscii` | `(i32) : i32` |
| `hexVal(c)` | `(i32) : i32`, the nibble value 0..15 of a hex digit, or `-1` |
| `hexLower(nibble)` / `hexUpper(nibble)` | `(i32) : i32`, the hex digit of a nibble 0..15 |

`isWhitespace` is the C `isspace` set: space, tab, line feed, vertical tab, form feed and carriage return. `isPrintable` covers `' '` through `'~'`.

## `std/core/bits`

Bit-level arithmetic over raw patterns.

The counts, the byte swaps and the 64-bit rotates lower to one LLVM intrinsic each (population count, leading or trailing zeros, byte swap, rotate, bit reverse). The backend compiles each to a single instruction where the target has one.

The 32-bit rotates, the 32-bit bit reverse and the power-of-two helpers are plain Axle over shifts. The operand is a raw bit pattern, so the sign is ignored by the counts.

| fn | sig |
|---|---|
| `popcount32` / `leadingZeros32` / `trailingZeros32` / `byteSwap32` / `bitReverse32` | `(i32) : i32` |
| `popcount64` / `leadingZeros64` / `trailingZeros64` | `(i64) : i32` |
| `byteSwap64` / `bitReverse64` | `(i64) : i64` |
| `rotateLeft32` / `rotateRight32` | `(x : i32, n : i32) : i32` |
| `rotateLeft64` / `rotateRight64` | `(x : i64, n : i32) : i64` |
| `isPowerOfTwo32` / `nextPowerOfTwo32` | `(i32) : bool` / `(i32) : i32` |
| `isPowerOfTwo64` / `nextPowerOfTwo64` | `(i64) : bool` / `(i64) : i64` |

**Conventions.**

- `leadingZerosN(0)` and `trailingZerosN(0)` are `N`.
- Rotates take `n` modulo the width.
- `nextPowerOfTwo*(x)` for `x <= 1` is `1`.

`nextPowerOfTwo*` saturates at the largest power of two the type holds (2^30 for `i32`, 2^62 for `i64`) instead of shifting into the sign bit. Above that bound the result is *below* `x`, so a caller that sizes a buffer from it checks the bound first.

## `std/core/bytes`

Shared byte-level primitives for the pure-Axle stdlib: the low-level toolbox that the hand-rolled scanners, encoders and parsers (`version`, `url`, `escape`, `csv`, `json`, `encoding`, …) reuse instead of rewriting the same loop.

**Two lengths.** A `string` has a byte length and a codepoint length, and they differ on any non-ASCII text. `byteLength` counts octets and is the bound of a `byteAt` walk. `length` counts codepoints and is the bound of a character walk. The byte walkers in this module use `byteLength`.

**Buffers.** A scratch buffer is an allocation from `new T[n]` (see [`../memory/tiers/dynamic-arrays.md`](../memory/tiers/dynamic-arrays.md)), addressed as a `ptr<i8>`.

The buffer travels as a pointer rather than an `i64`, so each access keeps the provenance of its allocation. An address carried as an integer would force a `(buffer + offset) as ptr<i8>` cast at every access. The resulting `inttoptr` is a pointer that alias analysis must assume can point anywhere.

`bytePtrFromAddr` is the one confined adapter from a raw address. It is used where scratch space is a stack `i32[N]` array, the one shape that cannot decay to a pointer.

| fn | sig | role |
|---|---|---|
| `bytePtrFromAddr(addr)` | `(i64) : ptr<i8>` | the confined adapter from a raw address to an indexable byte pointer |
| `putByte(buffer, offset, value)` | `(ptr<i8>, i64, i32) : void` | write one byte into a scratch buffer |
| `getByte(buffer, offset)` | `(ptr<i8>, i64) : i32` | read one byte, `0..255` |
| `putStr(buffer, offset, lit)` | `(ptr<i8>, i64, string) : i64` | copy a literal's bytes; returns the next offset |
| `putStrLen(buffer, offset, lit, litLen)` | `(ptr<i8>, i64, string, i64) : i64` | as `putStr`, with the byte length supplied, so the length is not measured again; a length past `lit`'s bytes is clamped to them |
| `findByte(s, start, end, target)` | `(string, i64, i64, i32) : i64` | first index of `target` in `[start, end)` (the window is clamped to the string), `-1` if absent |
| `rfindByte(s, start, end, target)` | `(string, i64, i64, i32) : i64` | last index of `target` in `[start, end)` (clamped likewise), `-1` if absent |
| `findFirstOf3(s, start, end, a, b, c)` | `(string, i64, i64, i32, i32, i32) : i64` | first index of any of three bytes |
| `bytesMatchAt(s, sub, subl, at)` | `(string, string, i64, i64) : bool` | whether `sub`'s first `subl` bytes match `s` at `at`; a window that leaves either string does not match |
| `byteRangeCompare(a, aStart, aEnd, b, bStart, bEnd)` | `(string, i64, i64, string, i64, i64) : i32` | lexicographic compare of two byte ranges |
| `putUtf8(buffer, offset, codepoint)` | `(ptr<i8>, i64, i32) : i64` | UTF-8 encode one scalar; returns the next offset |
| `utf8Valid(buffer, len)` | `(ptr<i8>, i64) : bool` | strict UTF-8 validation |

Single-character classification and case or hex conversion live in `std/core/ascii`, not here.

## `std/core/checks`

Preconditions and state invariants. Each helper throws when its condition fails, so the caller can catch and recover. The `message` argument is forwarded into the exception, so `e.message` reads it back in the handler.

| fn | sig | throws |
|---|---|---|
| `requireTrue(condition, message)` | `(bool, string) : void` | `IllegalArgumentException` |
| `requireFalse(condition, message)` | `(bool, string) : void` | `IllegalArgumentException` |
| `requirePositive(value, message)` | `(i64, string) : void` | `IllegalArgumentException` |
| `requireNonNegative(value, message)` | `(i64, string) : void` | `IllegalArgumentException` |
| `requireInRange(value, min, max, message)` | `(i64, i64, i64, string) : void` | `IllegalArgumentException` |
| `requireNonEmpty(s, message)` | `(string, string) : void` | `IllegalArgumentException`, with the text `requireNonEmpty: ` prepended to `message` |
| `checkState(condition, message)` | `(bool, string) : void` | `IllegalStateException` |
| `fail(message)` | `(string) : void` | `IllegalStateException`, always |

The naming follows the usual split. `require*` is a precondition on an argument, and it throws `IllegalArgumentException` so a catch can tell a bad input from a bad state. `checkState` is an invariant on the object, and it throws `IllegalStateException`. `fail` is for a branch the type checker cannot prove dead.

`requirePositive` rejects zero, and `requireNonNegative` accepts it.

## `std/core/util`

Three small generic classes. All are written in pure Axle, with no native.

```axle
use std::core::util::Optional;

fn firstOr(present : bool, v : i32) : i32 {
    let found : Optional<i32> = new Optional<i32>(present, v);
    return found.orElse(-1);
}
```

### `class Pair<A, B>`

An immutable pair. `first` and `second` are set once at construction.

| Field | Type |
|---|---|
| `first` | `A` |
| `second` | `B` |

| Method | Signature |
|---|---|
| `constructor(first, second)` | `(A, B)`, stores both fields |

### `class Optional<T>`

A value or an absence. The `map`, `filter` and `ifPresent` methods take a function argument and are not provided yet (see Limits).

| Field | Type | Notes |
|---|---|---|
| `has` | `bool` | `true` when a value is held |
| `value` | `T` | a placeholder when `has` is `false`; never read then |

| Method | Signature | Notes |
|---|---|---|
| `constructor(present, v)` | `(bool, T)` | `present` says whether `v` is a real value |
| `isPresent` / `isEmpty` | `() : bool` | the two halves of the same test |
| `orElse(fallback)` | `(T) : T` | the contained value when present, else `fallback` |

### `class OptionalCell<T>`

A cell that may be empty, kept in an `Optional<T>` of its own. It is the library's example of a generic class naming another on its type parameter: `OptionalCell<i32>` holds an `Optional<i32>`. The class exports that application in `HirClassExport::abstract_instances`, so a user compilation mints it before it resolves the carried bodies (see [`../sema/lowering/stdlib-class-synthesis.md`](../sema/lowering/stdlib-class-synthesis.md)).

| Field | Type |
|---|---|
| `held` | `Optional<T>` |

| Method | Signature | Notes |
|---|---|---|
| `constructor(present, v)` | `(bool, T)` | builds the held `Optional<T>` |
| `isPresent` | `() : bool` | forwards to the held value |
| `orElse(fallback)` | `(T) : T` | the held value when present, else `fallback` |

## See also

- [`README.md`](README.md): the stdlib surface index this module belongs to.
- [`numeric.md`](numeric.md): the arithmetic and conversion surface, which the byte and bit helpers here feed.
- [`../codegen/pipeline/dispatch/routing.md`](../codegen/pipeline/dispatch/routing.md): the bit intrinsics these wrappers call, and the one lowering they share.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `Optional.map(fn)`, `filter(fn)`, `ifPresent(fn)` | Not provided. They need a function-typed parameter that the stdlib surface does not yet accept. | The stdlib class for the optional value, once lambda parameters reach the stdlib build. |
| `Optional.get()` throwing `NoSuchElementException` on an absent value | Not provided. The surface file records that a throwing typed return is the blocker. | `axle/core/util.axle`, once a throwing return of a generic `T` is accepted. |
