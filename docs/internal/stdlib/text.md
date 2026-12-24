# `std/text` + sub-modules

**What it is.** String operations and text helpers: parsing and rendering values, growing a string, regular expressions, CSV, JSON, encodings, escapers, URLs, versions and hashes. **Why it matters.** Most of it is a method on the `string` or on the value, so you rarely import anything. **How to use it.** Call the method on the value. Reach for a module only when the operation is not about one value.

```axle
use std::text::StringBuilder;
use std::text::url;

fn greeting(name : string) : string ! ParseException {
    let sb : StringBuilder = new StringBuilder();
    sb.append("hello, ").append(name).appendChar(33);   // "!"
    let n : i32 = "42".toI32();                          // parse is a method on the text
    let q : string = url::urlEncode(sb.toString());
    return q;
}
```

## `std/text` — string operations (internal lowering targets)

The per-`string` operations are the **builtin methods and properties** on the `string` type (`s.length`, `s.substring(a, b)`, `s.toUpperCase()`, …), plus the `+` concatenation operator. Sema lowers each one to a `__`-prefixed free function.

The canonical symbol names are pinned in `axle_common::abi::stdlib_text`, for example `STRING_LENGTH = "__stringLength"`, `STRING_CONCAT = "__stringConcat"` and `STRING_CHAR_AT = "__stringCharAt"`. These targets are internal: user code reaches them through the method, property and operator surface, never by name.

| lowering target | operation | sig | throws |
|---|---|---|---|
| `__stringLength` | length | `(string) : i32` | — |
| `__stringIsEmpty` / `__stringIsBlank` | empty / blank test | `(string) : bool` | — |
| `__stringSubstring(s, start, end)` | substring | `(string, i32, i32) : string` | `IndexOutOfBoundsException` |
| `__stringSubstringFrom(s, start)` | substring-from | `(string, i32) : string` | `IndexOutOfBoundsException` |
| `__stringTrim` / `__stringTrimStart` / `__stringTrimEnd` | trim | `(string) : string` | — |
| `__stringToLowerCase` / `__stringToUpperCase` | case fold | `(string) : string` | — |
| `__stringStartsWith` / `__stringEndsWith` / `__stringContains` | prefix / suffix / substring test | `(string, string) : bool` | — |
| `__stringIndexOf` / `__stringLastIndexOf` | index-of | `(string, string) : i32` | — (`-1` if absent) |
| `__stringReplace(s, from, to)` | replace | `(string, string, string) : string` | — |
| `__stringConcat(a, b)` / `__stringReverse` | concat (`+`) / reverse | `(string, string) : string` / `(string) : string` | — |
| `__stringEquals` / `__stringEqualsIgnoreCase` | equality | `(string, string) : bool` | — |
| `__stringCompare(a, b)` | ordering | `(string, string) : i32` | — |
| `__stringCharAt(s, i)` (Unicode codepoint; `-1` if out of range) | char-at | `(string, i32) : i32` | — |
| `__stringPadStart(s, len, c)` / `__stringPadEnd(s, len, c)` (pad with codepoint `c`) | pad | `(string, i32, i32) : string` | — |
| `__stringHashCode(s)` (31-polynomial string hash) | hash | `(string) : i32` | — |
| `__stringRepeat(s, n)` (`""` when `n <= 0`) | repeat | `(string, i32) : string` | — |

> The symbol names were checked against `axle_common::abi::stdlib_text`, and the
> trim, case, blank and repeat rows match their declarations in
> `axle/text/text.axle`.
>
> **Unverified:** the substring throws and the `-1` answer of `__stringCharAt`
> were not traced to their bodies.

`__stringHashCode`, `__stringEquals`, `__stringEqualsIgnoreCase` and `__stringCompare` read their operands' byte length through the `byteLength` property. That property lowers to a pure-LLVM header read: `gep -8`, a `load i64`, and a mask that clears `STRING_STATIC_LEN_TAG`. It does not call the `strByteLen` FFI shim (`std/ffi/libc/cstr`).

Both operands are non-nullable `string`s at these call sites, which is the invariant `cmp_strings` enforces before `__stringEquals`.

`__stringEquals` is the compare side of every `HashMap<string, V>` probe. It reads the same key length as the hash does earlier in the same probe, so the two reads can be folded into one.

### Public free functions

Called by name in user code:

| fn | sig | throws |
|---|---|---|
| `parseI32` / `parseI64` / `parseU32` / `parseU64` | `(string) : i32` / `i64` / `u32` / `u64` | `ParseException` |
| `parseF64` / `parseBool` | `(string) : f64` / `bool` | `ParseException` |
| `i64ToString` / `f64ToString` | `(i64) : string` / `(f64) : string` | — |
| `bytesToString(buf, len)` | `(i8[], i64) : string` | — |
| `bytesToStringStrict(buf, len)` | `(i8[], i64) : string` | `IllegalArgumentException` |
| `bufferAddr(buf)` | `(i8[]) : i64` | — |

The float and boolean parsers accept exactly the literals the source grammar
has. `parseF64` refuses `inf`, `infinity`, `NaN` and an exponent that overflows
to an infinity (`1e400`), so its result is always finite; underflow to zero is
ordinary rounding and is accepted. `parseBool` accepts `true` / `false` in any
ASCII case and refuses `1`, `0`, `yes` and `no`.

`bytesToString` and `bufferAddr` are the two safe bridges the module's own string builders use. They materialise a `string` from a scratch byte buffer, and they confine the one `array → ptr` decay to a native call inside an `unsafe` block, so a call site carries no raw cast.

Two gateways, not one:

- **`stringFromBytes(buf : ptr, len)`** — validating. An interior NUL is refused (the payload is NUL-terminated for the C boundary, so a byte inside would cut that view short); it declares `! IllegalArgumentException` and its call site gets a post-call poll.
- **`stringFromBytesRaw(buf : ptr, len)`** — total. Keeps every byte, and is what `bytesToString` uses: a builder derives its bytes from an Axle string or an ASCII alphabet, so the raise cannot fire there and must not make the whole string surface checked-throwing.
- **`bytesToStringStrict`** — the validating twin of `bytesToString`, for a decoder whose output is arbitrary bytes (hex, base64).

- **Rendering is a method on the value.**
  - `v.toString()` works for `i32`, `i64`, `f64`, `f32`, `bool` and the four unsigned widths. It resolves through `primitive_methods` onto `__i32ToString`, `__boolToString` and the like.
  - The `f32` formatter renders through the `f64` one, since every `f32` widens exactly.
  - The `u64` formatter is unsigned end to end, because a value above `i64::MAX` has no signed rendering.
- **Parsing is a method on the text.**
  - `s.toI32()`, `s.toI64()`, `s.toF64()` and `s.toBool()` resolve onto `__stringToI32` and its siblings, which wrap the `parseI32`, `parseI64`, `parseF64` and `parseBool` natives.
  - The throwing contract travels with the method. Each declares `ParseException`, so the caller needs a `try` or an enclosing `!`, exactly as for a written-out `parseI32(s)`.

### `class StringBuilder`

A growable UTF-8 byte buffer, written in pure Axle with no native shim. Its buffer is `data : i8[]`, allocated with `new i8[16]` and starting at 16 bytes, with `len` and `cap` beside it. Mutators return `self`, so calls chain, and each declares `mut self`.

| Method | Signature |
|---|---|
| `append(s)` / `appendI32` / `appendI64` / `appendF64` / `appendBool` | `(T) : StringBuilder` |
| `appendChar(c)` (`c` is a Unicode codepoint) | `(i32) : StringBuilder` |
| `length` (UTF-8 character count, fits `i32`) / `byteLength` (byte count) | `() : i32` / `() : i64` |
| `isEmpty` | `() : bool` |
| `toString` (a fresh owned `string`; the builder stays usable) | `() : string` |
| `clear` / `reverse` | `() : StringBuilder` |
| `dispose` (logical clear; the buffer is not released) | `() : void` |

**Growth.** Every writer reserves what it needs first. The reservation doubles the capacity from a floor of 16 until it fits, so `n` appends cost `O(n)` amortised rather than one reallocation per append.

The doubling is written in the `alloc; copy; free; publish` form. In a user program, `hir_passes::idioms::realloc_idiom` folds that form into one stamped `realloc`.

The stdlib's copy is not folded, because the fold is a property of one `HirProgram` and cannot reach inside the stdlib's bitcode (see [`../sema/analyses/lowering-stamps/allocation.md`](../sema/analyses/lowering-stamps/allocation.md)).

**Ownership.** `toString` makes exactly one allocation and one copy. The builder keeps its buffer, so a loop that calls `toString` allocates on every iteration.

`clear` and `dispose` both keep the capacity for reuse. The backing `i8[]` is reclaimed by the synthesised destructor when the builder leaves scope, so nothing is freed by hand.

```axle
use std::text::StringBuilder;

fn join(parts : string) : string {
    let sb : StringBuilder = new StringBuilder();
    sb.append(parts).appendChar(10);
    return sb.toString();   // one fresh string; sb stays usable
}
```

## `std/text/boxing` — radix conversions and the two remaining façades

Pure Axle, with no native shim. This module holds what the primitive method surface cannot reach.

**Decimal parsing, decimal rendering and `f64` classification are not here.** They are methods on the value (`s.toI32()`, `v.toString()`, `x.isNaN()`), and the type bounds are `std/numeric/math` free functions (`math::i32Min()` and the like). Nothing in this module duplicates them. No fieldless `I32`, `I64`, `F64` or `Bool` class holds them, because each would be a class with no field, which the [surface convention](surface-convention.md) does not admit.

The `char` value operations (`c.toI32()`, `c.isDigit()`, `c.toUpperCase()`, …) are methods on the value too. They resolve through `primitive_methods` onto the `__char*` free functions in this module. The `Char` facade's method bodies delegate to those same functions, so the two spellings answer identically.

### Radix free functions

The radix (binary and hex) rendering has a method form for every integer width: `v.toHex()` and `v.toBin()`, with `v.toOct()` on `i32` only. The methods are backed by `__i32ToHex`, `__i64ToBin`, `__u32ToHex` and the like. The unsigned renderers share `__formatHex` and `__formatBinary` with the signed ones.

The parse-with-explicit-base form has no method row, because the base is a second subject:

| fn | sig | throws |
|---|---|---|
| `parseI32Base(s, base)` / `parseI64Base(s, base)` (radix 2 to 36) | `(string, i32) : i32` / `(string, i32) : i64` | `ParseException` |

Text too large for the type throws rather than wrapping. Axle's `+` and `*` wrap, so the shared accumulator runs **negative**. `i64::MIN` has no positive counterpart, so the negative side is the only one that holds every input either sign can produce.

The accumulator is tested against its limit before each multiply and before each subtraction. The range check in `parseI32Base` cannot stand in for that test, because by the time it looks, a wrapped value is already inside the range it checks.

### `class Float`

The `f32` facade holds only what has no receiver: the `parse` producer and the special constants. The value operations are methods on the value, for example `x.toString()`, `x.isNaN()` and `x.sqrt()`. They resolve through `primitive_methods` onto the `__f32*` free functions in `std/numeric/math` and `std/numeric/ieee`.

Parsing round-trips through the `f64` primitive, since widening `f32 → f64` is a lossless cast. The constants and the three predicates are the IEEE encoding read at the narrow width.

The facade only delegates: `__f32FromBits`, `__f32IsNaN`, `__f32IsFinite` and `__f32IsInfinite` live in `std/numeric/ieee`, imported here with `use std::numeric::ieee::{…}`.

Why the encoding is read rather than `v != v` is argued in [`numeric.md`](numeric.md#ieee-classification-reads-the-encoding).

| Remaining static (no receiver) | Signature | Throws |
|---|---|---|
| `parse(s)` | `(string) : f32` | `ParseException` |
| `min` (smallest positive normal) / `max` (largest finite) / `positiveInfinity` / `negativeInfinity` / `notANumber` | `() : f32` | — |

`toString`, `isNaN`, `isInfinite` and `isFinite` also stay on the class as thin delegations, for a caller that reached the class form first. The method `x.isNaN()` is the spelling to prefer.

### `class Char`

A facade for the same reason: `char` is not a receiver the dispatcher admits. It bridges `char`, a 32-bit Unicode scalar value, and the plain `i32` codepoint form that `string`'s per-character surface (`charAt`, `appendChar`) already uses.

`toI32` and `fromI32` are a same-width reinterpretation, since `char` and `i32` are both 4-byte stack slots and a `char`'s storage is its codepoint.

Every other method composes on the existing Unicode-aware `string` primitives (case fold, blank test) rather than re-implementing classification.

| Remaining static (no receiver) | Signature | Throws |
|---|---|---|
| `fromI32(cp)` | `(i32) : char` | `IllegalArgumentException` (not a valid scalar value) |
| `parse(s)` (`s` must hold exactly one character) | `(string) : char` | `ParseException` |
| `min` (`U+0000`) / `max` (`U+10FFFF`) | `() : char` | — |

The value operations are methods on the receiver. Each delegates to the same `__char*` free function the facade calls: `c.toI32()`, `c.toString()`, `c.isDigit()` (ASCII `'0'` to `'9'`), `c.isWhitespace()` (Unicode, via `string.isBlank()`), `c.toUpperCase()` and `c.toLowerCase()`. The Unicode fold leaves the character unchanged when the fold would change the character count, as with German `ß`. The `Char::` spellings stay reachable and answer identically.

Neither class needs a compiler-side `char`, `i32` or `f32` FFI boundary. `f32` lowers to a real LLVM type with existing `as`-cast support, and the `char`-to-`i32` bridge is the same reinterpretation idiom the IEEE bit-pattern constants use. Sema has no dedicated cast rule for either.

## `std/text/regex`

A `Pattern` is compiled once and reused. A `Matcher` walks one input. It holds its own share of the compiled regex, so it stays usable after the `Pattern` it was built from is released.

`Pattern.matches` builds its anchored form (`^(?:pattern)$`) from the compiled pattern's source on every call, so it compiles a regex per call. `find`, `replaceAll`, `replaceFirst`, `split` and `matcher` read the stored compiled regex.

### `class Pattern : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(regex)` | `(string)` | — |
| `matcher(input)` | `(string) : Matcher` | — |
| `matches(input)` (anchored) / `find(input)` | `(string) : bool` | — |
| `replaceAll(input, repl)` / `replaceFirst(input, repl)` | `(string, string) : string` | — |
| `split(input)` | `(string) : string`, the pieces joined by `\n` | — |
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

An RFC 4180 single-row parser. A field comes back byte for byte (a non-ASCII field round-trips through `csvEncode`), and `csvEncode` quotes a field holding `,`, `"`, `
` or ``.

| fn | sig | throws |
|---|---|---|
| `csvFieldCount(line)` | `(string) : i32` | — |
| `csvField(line, index)` | `(string, i32) : string` | `IndexOutOfBoundsException` |
| `csvEncode(field)` | `(string) : string` | — |
| `csvJoin2(a, b)` | `(string, string) : string` | — |

## `std/text/json`

Recursive-descent validation and escape helpers, written in pure Axle over byte indexing, with no allocation and no FFI. The one exception is `jsonF64ToString`, which stays native to produce exact IEEE-754 shortest round-trip text. NaN and the infinities render as `null`.

| fn | sig | throws |
|---|---|---|
| `jsonValidate(text)` | `(string) : bool` | `ParseException` past the nesting bound |
| `jsonEscapeString(s)` / `jsonQuoteString(s)` | `(string) : string` | — |
| `jsonI64ToString(v)` / `jsonF64ToString(v)` / `jsonBoolToString(v)` | `(T) : string` | — |
| `jsonNull()` | `() : string` | — |

`jsonValidate` bounds object/array nesting at `MAX_JSON_NESTING_DEPTH` (32, exported beside the function):

- **Why** — every container level costs at least two stack frames, so the bound keeps a deeply nested untrusted document from overflowing the process stack (a SIGSEGV that compiled Axle cannot catch). It is the bound the compiler's frontend parser puts on untrusted source.
- **Signal** — past the bound it raises `ParseException`, distinct from the `false` of a malformed document: a caller can tell "not JSON" from "too deep to read safely".
- **Readers** — `Json::parse` propagates the refusal. The accessors re-walk a document already validated against the same bound; a deeper one (reachable only through the unvalidated constructor) reads as unreadable and answers their neutral values.

### `class Json`

A parsed document. `Json::parse` validates the text, and the accessors read a member by key.

| Method | Signature | Throws |
|---|---|---|
| `Json::parse(text)` (static) | `(string) : Json` | `ParseException` |
| `has(key)` | `(string) : bool` | — |
| `text(key)` | `(string) : string` | — |
| `int(key)` | `(string) : i64` | — |
| `num(key)` | `(string) : f64` | — |
| `flag(key)` | `(string) : bool` | — |

```axle
use std::text::json::Json;

fn port(config : string) : i64 ! ParseException {
    let doc : Json = Json::parse(config);
    return doc.int("port");
}
```

## `std/text/encoding`

Hex (lowercase, no spaces), base64 standard (`+/`, padded) and base64url (`-_`, no padding). The vectors follow RFC 4648. `base64Decode` accepts `=` only as trailing padding, at most two: padding followed by data, or a third `=`, raises `ParseException`.

| fn | sig | throws |
|---|---|---|
| `hexEncode(s)` / `base64Encode(s)` / `base64UrlEncode(s)` | `(string) : string` | — |
| `hexDecode(s)` / `base64Decode(s)` / `base64UrlDecode(s)` | `(string) : string` | `ParseException`, `IllegalArgumentException` |

## `std/text/escape`

Context escapers. `sqlEscapeLiteral` is not a substitute for a prepared statement, and doubles the quote only: it holds for standard-conforming literals (SQLite, PostgreSQL by default, MySQL with `NO_BACKSLASH_ESCAPES`), not for a server that reads a backslash as an escape.

| fn | sig |
|---|---|
| `htmlEscape(s)` / `htmlAttrEscape(s)` / `htmlUnescape(s)` | `(string) : string` |

`htmlUnescape` leaves a numeric reference to NUL (`&#0;`) as written: a string never carries a NUL.

`shellQuoteWindows` refuses what `cmd.exe` cannot be given as text — `%`, CR, LF, and a backslash directly before a quote — as the subprocess encoder does. It doubles a trailing run of backslashes so it cannot escape the closing quote.

| fn | sig | throws |
|---|---|---|
| `shellQuotePosix(s)` | `(string) : string` | — |
| `shellQuoteWindows(s)` | `(string) : string` | `IllegalArgumentException` |
| `sqlEscapeLiteral(s)` | `(string) : string` | — |

## `std/text/uuid`

RFC 4122 version 4. Each UUID's 16 bytes come from the OS entropy source; only when it refuses does a clock-seeded SplitMix64 state stand in. **It is an identifier, not a secret: do not use it for tokens.**

| fn | sig | throws |
|---|---|---|
| `uuidV4()` (36 characters) / `uuidV4Hex()` (32 characters) | `() : string` | — |
| `uuidIsValid(s)` | `(string) : bool` | — |
| `uuidNormalize(s)` | `(string) : string` | `ParseException` |

## `std/text/url`

RFC 3986 percent-encoding, in a standard and a form variant, and a full URL decomposition.

| fn | sig | throws |
|---|---|---|
| `urlEncode(s)` / `urlEncodeForm(s)` | `(string) : string` | — |
| `urlDecode(s)` / `urlDecodeForm(s)` | `(string) : string` | `ParseException` |
| `urlScheme` / `urlHost` / `urlPath` / `urlQuery` / `urlFragment` | `(string) : string` | — |
| `urlPort(url)` | `(string) : i32`, `-1` if absent, signed or non-numeric | — |

`urlHost` and `urlPort` keep a bracketed IPv6 literal whole (`[::1]`): only a `:` after the closing bracket starts a port. `urlQuery` stops at the first `#`, so a `?` inside the fragment is not a query.

## `std/text/version`

Strict SemVer 2.0.0. Comparison follows the precedence rules, so `1.10.0` sorts after `1.2.0`.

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
| `hashString(s)` (SipHash-1-3 keyed with zero; the same digest on every run, so not HashDoS-safe) | `(string) : i64` |
| `hashI64(v)` (SplitMix64 finaliser, seed 0) | `(i64) : i64` |
| `hashCombine(a, b)` (Boost-style) | `(i64, i64) : i64` |

`hashStringSeeded` is the internal `HashMap<string, V>` and `HashSet<string>` hash. It reads a message's tail without a loop: one overlapping `__string_word_at` from eight bytes up, two overlapping `__string_word32_at` from four to seven bytes, and the first, middle and last `__string_byte_at` below four bytes.

The `hash_key` compiler builtin routes string keys here, see `axle_codegen_lowering::builtins::hash`. The pair `(k0, k1)` is the process-random 128-bit key held in `@axle_hash_seed_lo` and `_hi`.

The key is drawn at `main`'s prologue under the `uses_hash_key` stamp (see [`../sema/analyses/shape.md`](../sema/analyses/shape.md)). So `hash_key(s)` and the key-zero `hashString(s)` agree only when the seed is dead.

Guard: `tests/samples/compile_pass/collections/hashmap_seed_is_process_random.axle` asserts that.

Every hash function in this module reads `s`'s byte length through the `byteLength` property, never through the `strByteLen` FFI shim. That is why `__stringEquals` and the hash can fold their length reads into one (see the note above on `__stringEquals`).

## `std/text/checksum`

| fn | sig |
|---|---|
| `crc32(data)` / `crc32Update(seed, data)` | `(string) : i64` / `(i64, string) : i64` |
| `adler32(data)` / `adler32Update(seed, data)` | `(string) : i64` / `(i64, string) : i64` |

Both fold every UTF-8 byte of the string, not one per codepoint.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `hashString(s)` as a public hash | Deterministic across runs because its key is zero, so it is not HashDoS-safe. Use the seeded backend for a map. | A seeded public variant in `axle/text/hashing.axle`. |
| `uuidV4` for security | Not a cryptographic source, by design. | A CSPRNG-backed generator in the runtime, behind a separate function. |
| `__stringSubstring` and the other lowering rows | The symbol names are pinned. The row signatures are not each re-checked (see the note above). | Re-check each row against its lowering in `axle_codegen_lowering/src/builtins/strings.rs`. |
