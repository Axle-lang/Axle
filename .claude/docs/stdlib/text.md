# `std/text` + sub-modules

## `std/text` — free functions

| fn | sig | throws |
|---|---|---|
| `stringLength` | `(string) : i32` | — |
| `stringIsEmpty` / `stringIsBlank` | `(string) : bool` | — |
| `stringSubstring(s, start, end)` | `(string, i32, i32) : string` | `IndexOutOfBoundsException` |
| `stringSubstringFrom(s, start)` | `(string, i32) : string` | `IndexOutOfBoundsException` |
| `stringTrim` / `stringTrimStart` / `stringTrimEnd` | `(string) : string` | — |
| `stringToLowerCase` / `stringToUpperCase` | `(string) : string` | — |
| `stringStartsWith` / `stringEndsWith` / `stringContains` | `(string, string) : bool` | — |
| `stringIndexOf` / `stringLastIndexOf` | `(string, string) : i32` | — (-1 if absent) |
| `stringReplace(s, from, to)` | `(string, string, string) : string` | — |
| `stringConcat(a, b)` / `stringReverse` | `(string, string) : string` / `(string) : string` | — |
| `stringEquals` / `stringEqualsIgnoreCase` | `(string, string) : bool` | — |
| `stringCompare(a, b)` | `(string, string) : i32` | — |
| `stringCharAt(s, i)` (Unicode codepoint; -1 if out of range) | `(string, i32) : i32` | — |
| `stringPadStart(s, len, c)` / `stringPadEnd(s, len, c)` (pad with codepoint `c`) | `(string, i32, i32) : string` | — |
| `stringHashCode(s)` (31-polynomial string hash) | `(string) : i32` | — |
| `parseI32` / `parseI64` / `parseF64` / `parseBool` | `(string) : i32`/`i64`/`f64`/`bool` | `ParseException` |
| `i32ToString` / `i64ToString` / `f64ToString` / `boolToString` | `(T) : string` | — |

String repetition is an internal helper only: `__stringRepeat(s : string, n : i32) : string` (`""` when `n <= 0`) is `__`-prefixed and not part of the public free-function surface.

The module also exposes two safe FFI bridges its own string builders use to materialise a `string` from a scratch byte buffer — `bytesToString(buf : i8[], len : i64) : string` and `bufferAddr(buf : i8[]) : i64` — which confine the single `array → ptr` decay to the native `stringFromBytes` inside an `unsafe` block (so call sites carry no raw `ptr` cast).

### `class StringBuilder`

Pure-Axle growable UTF-8 byte buffer (`data : i8[]` over `libc_malloc`,
plus `len` / `cap`; no native shim). Mutators return `this`.

| Method | Signature |
|---|---|
| `append(s)` / `appendI32` / `appendI64` / `appendF64` / `appendBool` | `(T) : StringBuilder` |
| `appendChar(c)` (`c` is a Unicode codepoint) | `(i32) : StringBuilder` |
| `length` (UTF-8 byte count, fits `i32`) / `byteLength` | `() : i32` / `() : i64` |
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

> ❌ Missing: `Float` (f32) / `Char` wrappers (FFI ABI gaps).

## `std/text/regex`

### `class Pattern implements Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(regex)` | `(string)` | `IllegalArgumentException` on bad syntax |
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

Recursive-descent validate + escape helpers (no `serde_json` dep).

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

## `std/text/checksum`

| fn | sig |
|---|---|
| `crc32(data)` / `crc32Update(seed, data)` | `(string) : i64` / `(i64, string) : i64` |
| `adler32(data)` / `adler32Update(seed, data)` | `(string) : i64` / `(i64, string) : i64` |
