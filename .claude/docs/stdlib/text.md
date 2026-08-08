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
`__stringCompare` read their operands' byte length through the
`__string_byte_len` compiler builtin (a pure-LLVM `gep -8 + load i64 +
and` header read, masking off `STRING_STATIC_LEN_TAG`) rather than the
`strByteLen` FFI shim (`std/ffi/libc/cstr`) the rest of `std/text` calls —
both operands are non-nullable `string`s at these call sites (the same
invariant `cmp_strings` enforces before reaching `__stringEquals`), the
same guarantee `hashStringSeeded` (`std/text/hashing`) already relies on
for the identical builtin. `__stringEquals` is the compare side of every
`HashMap<string, V>` probe (`self.keys[slot] == key` in
`std/collections/hashmap`) and now reads the same key's length the exact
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

`i32` and `bool` have no public free-function stringifier — use the boxing
classes `I32.toString(v)` / `Bool.toString(v)` (their internal targets are
`__i32ToString` / `__boolToString`).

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
| `toString` | `() : string` |
| `clear` / `reverse` | `() : StringBuilder` |
| `dispose` (free the backing buffer) | `() : void` |

## `std/text/boxing` — static-utility classes

Named after the primitive they convert (`I32` / `I64` / `F64` / `Bool`),
so they read naturally bare. Methods don't touch the synthesised handle.
All four are auto-imported via `[builtin_classes]` in `prelude.toml`.

### `class I32`

| Method | Signature | Throws |
|---|---|---|
| `parse(s)` / `parseBase(s, base)` (radix 2..=36) | `(string) : i32` / `(string, i32) : i32` | `ParseException` |
| `toString(v)` / `bin(v)` / `hex(v)` / `oct(v)` (unsigned 32-bit) | `(i32) : string` | — |
| `min` / `max` | `() : i32` | — |

### `class I64`

| Method | Signature | Throws |
|---|---|---|
| `parse(s)` / `parseBase(s, base)` (radix 2..=36) | `(string) : i64` / `(string, i32) : i64` | `ParseException` |
| `toString(v)` / `bin(v)` / `hex(v)` (unsigned 64-bit) | `(i64) : string` | — |
| `min` / `max` | `() : i64` | — |

### `class F64`

| Method | Signature | Throws |
|---|---|---|
| `parse(s)` | `(string) : f64` | `ParseException` |
| `toString(v)` / `isNaN(v)` / `isInfinite(v)` / `isFinite(v)` | `(f64) : string`/`bool` | — |
| `min` (smallest positive normal) / `max` (largest finite) / `positiveInfinity` / `negativeInfinity` / `notANumber` | `() : f64` | — |

### `class Bool`

| Method | Signature | Throws |
|---|---|---|
| `parse(s)` (`"true"` / `"false"`, case-insensitive) | `(string) : bool` | `ParseException` |
| `toString(v)` | `(bool) : string` | — |

### `class Float`

The `f32` sibling of `F64` — parsing/formatting round-trip through the
`f64` primitives (narrowing/widening between `f32` and `f64` is a
lossless-both-ways `as` cast), the special constants are materialised
from their exact 32-bit patterns via `__f32FromBits`.

| Method | Signature | Throws |
|---|---|---|
| `parse(s)` | `(string) : f32` | `ParseException` |
| `toString(v)` / `isNaN(v)` / `isInfinite(v)` / `isFinite(v)` | `(f32) : string`/`bool` | — |
| `min` (smallest positive normal) / `max` (largest finite) / `positiveInfinity` / `negativeInfinity` / `notANumber` | `() : f32` | — |

### `class Char`

Bridges `char` (a real 32-bit Unicode scalar value) and the plain
`i32` codepoint form `string`'s per-character surface (`charAt` /
`appendChar`) already uses. `toI32`/`fromI32` are a same-width
pointer-reinterpret (`char` and `i32` are both 4-byte stack slots, and
a `char`'s storage representation *is* its codepoint — not a lossy
bit-pattern trick like the IEEE special constants above); every other
method composes on the existing Unicode-aware `string` primitives
(case fold, blank test) instead of re-implementing classification.

| Method | Signature | Throws |
|---|---|---|
| `toI32(c)` / `fromI32(cp)` | `(char) : i32` / `(i32) : char` | — / `IllegalArgumentException` (invalid scalar value) |
| `parse(s)` (`s` must hold exactly one character) | `(string) : char` | `ParseException` |
| `toString(c)` | `(char) : string` | — |
| `min` (`U+0000`) / `max` (`U+10FFFF`) | `() : char` | — |
| `isDigit(c)` (ASCII `'0'..'9'`) / `isWhitespace(c)` (Unicode, via `string.isBlank()`) | `(char) : bool` | — |
| `toUpperCase(c)` / `toLowerCase(c)` (Unicode fold; unchanged when the fold changes the character count, e.g. German `ß`) | `(char) : char` | — |

Both `Float` and `Char` are pure Axle (`axle/text/boxing.axle`), no
native shim — the "FFI ABI gaps" once thought to block them turned
out not to require a compiler-side `char`/`i32` or `f32` FFI boundary
at all: `f32` already lowers to a real LLVM type with existing
`as`-cast support, and the `char`↔`i32` bridge is the same
pointer-reinterpret idiom `F64`'s bit-pattern constants already use
(no dedicated `char`/`i32` cast rule needed in sema).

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
| `csvJoin2` / `csvJoin3` / `csvJoin4` | `(string × N) : string` | — |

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

`hashStringSeeded(s, k0, k1)` is the internal `HashMap<string, V>` hash
backend (routed from the `hash_key` compiler builtin, see
`axle_codegen::builtins::hash`). `(k0, k1)` is the process-random 128-bit
key held in `@axle_hash_seed_lo` / `_hi`, drawn from the OS CSPRNG at
`main`'s prologue under the `uses_hash_key` stamp
([`../sema/analyses/shape.md`](../sema/analyses/shape.md)) — so
`hash_key(s)` and the key-0 `hashString(s)` agree only when the seed is
dead, which is exactly what
`tests/samples/compile_pass/collections/hashmap_seed_is_process_random.axle`
asserts. Every hash function in this module,
public or internal, reads `s`'s byte length through the
`__string_byte_len` compiler builtin, never the `strByteLen` FFI shim.
See `std/text/text`'s note on `__stringEquals` for why that matters:
`__stringEquals` reads the compare side of the same probe with the
identical builtin, so the two length reads of one key CSE into one.

## `std/text/checksum`

| fn | sig |
|---|---|
| `crc32(data)` / `crc32Update(seed, data)` | `(string) : i64` / `(i64, string) : i64` |
| `adler32(data)` / `adler32Update(seed, data)` | `(string) : i64` / `(i64, string) : i64` |
