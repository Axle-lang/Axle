# `std/text` + sub-modules

## `std/text` — string operations (internal lowering targets)

The per-`string` operations are the **builtin methods and properties** on the
`string` type (`s.length`, `s.substring(a, b)`, `s.toUpperCase()`, …) plus the
`+` concatenation operator. Sema lowers each to a `__`-prefixed free function
in `axle/text/text.axle`; the canonical symbol names are pinned in
`axle_common::abi::stdlib_text` (`STRING_LENGTH = "__stringLength"`,
`STRING_CONCAT = "__stringConcat"`, `STRING_CHAR_AT = "__stringCharAt"`, …).
These targets are internal — user code reaches them through the method /
property / operator surface, never by name.

| lowering target | operation | sig | throws |
|---|---|---|---|
| `__stringLength` | length | `(string) : i32` | — |
| `__stringIsEmpty` / `__stringIsBlank` | empty / blank test | `(string) : bool` | — |
| `__stringSubstring(s, start, end)` | substring | `(string, i32, i32) : string` | `IndexOutOfBoundsException` |
| `__stringSubstringFrom(s, start)` | substring-from | `(string, i32) : string` | `IndexOutOfBoundsException` |
| `__stringTrim` / `__stringTrimStart` / `__stringTrimEnd` | trim | `(string) : string` | — |
| `__stringToLowerCase` / `__stringToUpperCase` | case fold | `(string) : string` | — |
| `__stringStartsWith` / `__stringEndsWith` / `__stringContains` | prefix / suffix / substring test | `(string, string) : bool` | — |
| `__stringIndexOf` / `__stringLastIndexOf` | index-of | `(string, string) : i32` | — (-1 if absent) |
| `__stringReplace(s, from, to)` | replace | `(string, string, string) : string` | — |
| `__stringConcat(a, b)` / `__stringReverse` | concat (`+`) / reverse | `(string, string) : string` / `(string) : string` | — |
| `__stringEquals` / `__stringEqualsIgnoreCase` | equality | `(string, string) : bool` | — |
| `__stringCompare(a, b)` | ordering | `(string, string) : i32` | — |
| `__stringCharAt(s, i)` (Unicode codepoint; -1 if out of range) | char-at | `(string, i32) : i32` | — |
| `__stringPadStart(s, len, c)` / `__stringPadEnd(s, len, c)` (pad with codepoint `c`) | pad | `(string, i32, i32) : string` | — |
| `__stringHashCode(s)` (31-polynomial string hash) | hash | `(string) : i32` | — |
| `__stringRepeat(s, n)` (`""` when `n <= 0`) | repeat | `(string, i32) : string` | — |

`__stringHashCode` / `__stringEquals` / `__stringEqualsIgnoreCase` /
`__stringCompare` read their operands' byte length through the `byteLength`
property, which lowers to a pure-LLVM `gep -8 + load i64 + and` header read
(masking off `STRING_STATIC_LEN_TAG`) rather than to the `strByteLen` FFI shim
(`std/ffi/libc/cstr`) a `ptr` operand still needs —
both operands are non-nullable `string`s at these call sites (the same
invariant `cmp_strings` enforces before reaching `__stringEquals`), the
same guarantee `hashStringSeeded` (`std/text/hashing`) already relies on
for the identical builtin. `__stringEquals` is the compare side of every
`HashMap<string, V>` probe (`self.keys[slot] == key` in
`std/collections/hashmap`) and reads the same key's length the exact
same way `hashStringSeeded` does a few instructions earlier in the same
probe, so LLVM's CSE can fold the two reads into one instead of one
inline read plus a `call @axle_string_byte_len` into `libaxle_runtime.a`
it cannot see through.

### Public free functions

Called by name in user code:

| fn | sig | throws |
|---|---|---|
| `parseI32` / `parseI64` / `parseF64` / `parseBool` | `(string) : i32`/`i64`/`f64`/`bool` | `ParseException` |
| `i64ToString` / `f64ToString` | `(i64) : string` / `(f64) : string` | — |

- **Rendering is a method on the value.**
  - `v.toString()` for `i32` / `i64` / `f64` / `f32` / `bool` and the four
    unsigned widths, resolving through `primitive_methods` onto
    `__i32ToString` / `__boolToString` / … .
  - The `f32` formatter renders through the `f64` one (every `f32` widens
    exactly).
  - The `u64` formatter is unsigned end to end, since a value above
    `i64::MAX` has no signed rendering.
- **Parsing is a method on the text.**
  - `s.toI32()` / `s.toI64()` / `s.toF64()` / `s.toBool()`, onto
    `__stringToI32` and friends, which wrap the `parseI32` / `parseI64` /
    `parseF64` / `parseBool` natives.
  - The throwing contract travels with the method: each declares
    `ParseException`, so the caller needs its `try` or an enclosing `!` exactly
    as for a written-out `parseI32(s)`.

The module also exposes two safe FFI bridges its own string builders use to
materialise a `string` from a scratch byte buffer — `bytesToString(buf : i8[],
len : i64) : string` and `bufferAddr(buf : i8[]) : i64` — which confine the
single `array → ptr` decay to the native `stringFromBytes` inside an `unsafe`
block (so call sites carry no raw `ptr` cast).

### `class StringBuilder`

Pure-Axle growable UTF-8 byte buffer (`data : i8[]` over `libc_malloc`,
plus `len` / `cap`; no native shim). Mutators return `self`.

| Method | Signature |
|---|---|
| `append(s)` / `appendI32` / `appendI64` / `appendF64` / `appendBool` | `(T) : StringBuilder` |
| `appendChar(c)` (`c` is a Unicode codepoint) | `(i32) : StringBuilder` |
| `length` (UTF-8 character count, fits `i32`) / `byteLength` (byte count) | `() : i32` / `() : i64` |
| `isEmpty` | `() : bool` |
| `toString` (fresh owned `string`; the builder stays usable) | `() : string` |
| `clear` / `reverse` | `() : StringBuilder` |
| `dispose` (logical clear — the buffer is not released) | `() : void` |

**Growth.** The buffer starts at 16 bytes and every writer reserves what it
needs first; `_reserve` doubles the capacity from a floor of 16 until it fits,
so `n` appends cost `O(n)` amortised rather than a reallocation per append.
The doubling is written as the `alloc; copy; free; publish` form
`hir_passes::idioms::realloc_idiom` folds into one stamped `realloc`, which is why the
copy loop costs nothing at runtime (guard: `realloc_growth_published.axle`).

**Ownership.** `toString` performs exactly one allocation and one copy —
`stringFromBytes` materialises a **fresh owned** string and the builder keeps
its buffer, so a caller looping over `toString` allocates per iteration; `clear`
and `dispose` both keep the allocated capacity for reuse, and neither releases
it. The backing `i8[]` is reclaimed by the synthesised destructor when the
builder leaves scope — there is no buffer to free by hand.

## `std/text/boxing` — radix conversions and the two remaining façades

Pure Axle end to end, no native shim. What lives here is what the primitive
method surface cannot reach.

**Decimal parsing, decimal rendering and `f64` classification are not here.**
They are methods on the value — `s.toI32()`, `v.toString()`, `x.isNaN()` — and
the type bounds are `std/numeric/math` free functions (`math::i32Min()`, …).
Nothing in this module duplicates them, and no fieldless `I32` / `I64` / `F64`
/ `Bool` class holds them: each would be a class with no field, which the
surface convention does not admit.

The `char` value operations (`c.toI32()`, `c.isDigit()`, `c.toUpperCase()`, …)
are methods on the value too, resolving through `primitive_methods` onto the
`__char*` free functions in this module, and the `Char` facade's method bodies
delegate to those same functions so the two spellings answer identically.

### Radix free functions

The radix (binary / hex) rendering has a method form for every integer width —
`v.toHex()` / `v.toBin()` (`v.toOct()` on `i32`), backed by the `__i32ToHex` /
`__i64ToBin` / `__u32ToHex` / … free functions declared here; the unsigned
renderers share `__formatHex` / `__formatBinary` with the signed ones. What has
no method row is the **parse-with-explicit-base** form, since the base is a
second subject:

| fn | sig | throws |
|---|---|---|
| `parseI32Base(s, base)` / `parseI64Base(s, base)` (radix 2..=36) | `(string, i32) : i32` / `(string, i32) : i64` | `ParseException` |

Text too large for the type throws rather than wrapping. Axle's `+` and `*`
wrap, so the shared `__parseRadix` accumulator runs **negative** — `i64::MIN`
has no positive counterpart, so the negative side is the only one that holds
every input either sign can produce — and is tested against its limit before
each multiply and before each subtraction. `parseI32Base`'s own range check
cannot stand in for that: by the time it looks, a wrapped value is already
inside the range it checks.

### `class Float`

The `f32` facade holds only what has no receiver — the `parse` producer
and the special constants. The value operations are methods on the value
(`x.toString()`, `x.isNaN()`, `x.sqrt()`), resolving through the
`primitive_methods` table onto the `__f32*` free functions in
`std/numeric/math` and `std/numeric/ieee`; the primitive-receiver gate admits
`f32` ([`surface-convention.md`](surface-convention.md)).

Parsing round-trips through the `f64` primitive (widening `f32 → f64` is a
lossless `as` cast). The special constants and the three predicates are the
IEEE encoding read at the narrow width, and the façade only delegates:
`__f32FromBits`, `__f32IsNaN`, `__f32IsFinite` and `__f32IsInfinite` all live
in `std/numeric/ieee` beside their `f64` twins, imported here with
`use std::numeric::ieee::{…}`. Why the encoding and not `v != v` is argued
once, there ([`numeric.md`](numeric.md#ieee-classification-reads-the-encoding)).

| Remaining method (no receiver) | Signature | Throws |
|---|---|---|
| `parse(s)` | `(string) : f32` | `ParseException` |
| `min` (smallest positive normal) / `max` (largest finite) / `positiveInfinity` / `negativeInfinity` / `notANumber` | `() : f32` | — |

`toString` / `isNaN` / `isInfinite` / `isFinite` stay on the class as thin
delegations to the method surface, for a caller that reached the class form
first; the method `x.isNaN()` is the spelling to prefer.

### `class Char`

A class for the same reason: `char` is not a receiver the dispatcher admits.

Bridges `char` (a real 32-bit Unicode scalar value) and the plain `i32`
codepoint form `string`'s per-character surface (`charAt` / `appendChar`)
already uses. `toI32` / `fromI32` are a same-width pointer-reinterpret — `char`
and `i32` are both 4-byte stack slots and a `char`'s storage representation
*is* its codepoint, not a bit-pattern trick like the IEEE constants above.
Every other method composes on the existing Unicode-aware `string` primitives
(case fold, blank test) instead of re-implementing classification.

| Remaining method (no receiver) | Signature | Throws |
|---|---|---|
| `fromI32(cp)` | `(i32) : char` | `IllegalArgumentException` (invalid scalar value) |
| `parse(s)` (`s` must hold exactly one character) | `(string) : char` | `ParseException` |
| `min` (`U+0000`) / `max` (`U+10FFFF`) | `() : char` | — |

The value operations are methods on the receiver, each delegating to the same
`__char*` free function the facade calls: `c.toI32()` / `c.toString()` /
`c.isDigit()` (ASCII `'0'..'9'`) / `c.isWhitespace()` (Unicode, via
`string.isBlank()`) / `c.toUpperCase()` / `c.toLowerCase()` (Unicode fold;
unchanged when the fold changes the character count, e.g. German `ß`). The
`Char::` spellings above the table stay reachable and answer identically.

Neither class needs a compiler-side `char`/`i32` or `f32` FFI boundary: `f32`
lowers to a real LLVM type with existing `as`-cast support, and the
`char`↔`i32` bridge is the same pointer-reinterpret idiom the IEEE bit-pattern
constants use — no dedicated cast rule in sema.

## `std/text/regex`

### `class Pattern : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(regex)` | `(string)` | — |
| `matcher(input)` | `(string) : Matcher` | — |
| `matches(input)` (anchored) / `find(input)` | `(string) : bool` | — |
| `replaceAll(input, repl)` / `replaceFirst(input, repl)` | `(string, string) : string` | — |
| `split(input)` | `(string) : string` — joined by `\n` | — |
| `pattern` | `() : string` | — |
| `close` | `() : void` | `IOException` |

### `class Matcher`

| Method | Signature |
|---|---|
| `find` / `matches` | `() : bool` |
| `group` / `groupAt(index)` | `() : string` / `(i32) : string` |
| `groupCount` / `start` / `end` | `() : i32` |
| `reset` | `() : void` |
| `replaceAll(repl)` | `(string) : string` |

## `std/text/csv`

RFC 4180 single-row parser.

| fn | sig | throws |
|---|---|---|
| `csvFieldCount(line)` | `(string) : i32` | — |
| `csvField(line, index)` | `(string, i32) : string` | `IndexOutOfBoundsException` |
| `csvEncode(field)` | `(string) : string` | — |
| `csvJoin2(a, b)` | `(string, string) : string` | — |

## `std/text/json`

Recursive-descent validate + escape helpers, pure Axle (byte indexing,
no allocation, no FFI) except `jsonF64ToString` — that one stays native
for exact IEEE-754 shortest round-trip formatting (NaN/∞ → `null`).

| fn | sig |
|---|---|
| `jsonValidate(text)` | `(string) : bool` |
| `jsonEscapeString(s)` / `jsonQuoteString(s)` | `(string) : string` |
| `jsonI64ToString(v)` / `jsonF64ToString(v)` / `jsonBoolToString(v)` | `(T) : string` |
| `jsonNull()` | `() : string` |

## `std/text/encoding`

Hex (lowercase, no spaces) + base64 std (`+/`, padded) + base64url (`-_`, no padding). RFC 4648 vectors.

| fn | sig | throws |
|---|---|---|
| `hexEncode(s)` / `base64Encode(s)` / `base64UrlEncode(s)` | `(string) : string` | — |
| `hexDecode(s)` / `base64Decode(s)` / `base64UrlDecode(s)` | `(string) : string` | `ParseException` |

## `std/text/escape`

Context escapers — `sqlEscapeLiteral` is not a prepared-statement substitute.

| fn | sig |
|---|---|
| `htmlEscape(s)` / `htmlAttrEscape(s)` / `htmlUnescape(s)` | `(string) : string` |
| `shellQuotePosix(s)` / `shellQuoteWindows(s)` | `(string) : string` |
| `sqlEscapeLiteral(s)` | `(string) : string` |

## `std/text/uuid`

RFC 4122 v4. SplitMix64-seeded — **NOT for crypto tokens**.

| fn | sig | throws |
|---|---|---|
| `uuidV4()` (36 chars) / `uuidV4Hex()` (32 chars) | `() : string` | — |
| `uuidIsValid(s)` | `(string) : bool` | — |
| `uuidNormalize(s)` | `(string) : string` | `ParseException` |

## `std/text/url`

RFC 3986 percent-encoding (std + form variant), full URL decomposition.

| fn | sig | throws |
|---|---|---|
| `urlEncode(s)` / `urlEncodeForm(s)` | `(string) : string` | — |
| `urlDecode(s)` / `urlDecodeForm(s)` | `(string) : string` | `ParseException` |
| `urlScheme` / `urlHost` / `urlPath` / `urlQuery` / `urlFragment` | `(string) : string` | — |
| `urlPort(url)` | `(string) : i32` — -1 if absent | — |

## `std/text/version`

Strict SemVer 2.0.0.

| fn | sig | throws |
|---|---|---|
| `versionMajor(v)` / `versionMinor(v)` / `versionPatch(v)` | `(string) : i32` | `ParseException` |
| `versionPrerelease(v)` / `versionBuild(v)` | `(string) : string` | `ParseException` |
| `versionIsValid(v)` | `(string) : bool` | — |
| `versionCompare(a, b)` | `(string, string) : i32` | `ParseException` |

## `std/text/hashing`

| fn | sig |
|---|---|
| `fnv1aBytes(s)` / `djb2Bytes(s)` | `(string) : i64` |
| `hashString(s)` (key-0 keyed mix; deterministic across runs — not HashDoS-safe) | `(string) : i64` |
| `hashI64(v)` (SplitMix64, seed 0) | `(i64) : i64` |
| `hashCombine(a, b)` (Boost-style) | `(i64, i64) : i64` |

`hashStringSeeded` reads a message's tail without a loop: one overlapping
`__string_word_at` from eight bytes up, two overlapping `__string_word32_at`
from four to seven, and first / middle / last `__string_byte_at` below four.

`hashStringSeeded(s, k0, k1)` is the internal `HashMap<string, V>` hash
backend (routed from the `hash_key` compiler builtin, see
`axle_codegen::hir_codegen::builtins::hash`). `(k0, k1)` is the process-random 128-bit
key held in `@axle_hash_seed_lo` / `_hi`, drawn from the OS CSPRNG at
`main`'s prologue under the `uses_hash_key` stamp
([`../sema/analyses/shape.md`](../sema/analyses/shape.md)) — so
`hash_key(s)` and the key-0 `hashString(s)` agree only when the seed is
dead, which is exactly what
`tests/samples/compile_pass/collections/hashmap_seed_is_process_random.axle`
asserts. Every hash function in this module,
public or internal, reads `s`'s byte length through the `byteLength`
property, never the `strByteLen` FFI shim.
See `std/text/text`'s note on `__stringEquals` for why that matters:
`__stringEquals` reads the compare side of the same probe through the
identical lowering, so the two length reads of one key CSE into one.

## `std/text/checksum`

| fn | sig |
|---|---|
| `crc32(data)` / `crc32Update(seed, data)` | `(string) : i64` / `(i64, string) : i64` |
| `adler32(data)` / `adler32Update(seed, data)` | `(string) : i64` / `(i64, string) : i64` |
