---
title: "Strings and text"
description: "Work with Axle's immutable UTF-8 string type and the std/text surface — slicing, searching, formatting and encoding, much of it auto-imported."
tags: ["strings", "text", "utf-8", "formatting"]
---

# Strings and text

`string` is a built-in immutable UTF-8 type. The full operator and
method surface lives in `std/text` — the most-used members are
auto-imported, so basic operations need no `use`.

## Equality and ordering

```axle
let a : string = "hello";
let b : string = "Hello";

if (a.equals(b))                  { /* false */ }
if (a.equalsIgnoreCase(b))        { /* true  */ }

let cmp : i32 = a.compareTo(b);   // <0, 0, >0 — lexicographic, byte-order
```

**Never use `==` on strings** for value comparison — it compares
pointer identity, not content. Always use `equals` /
`equalsIgnoreCase`.

## Length and emptiness

```axle
let s : string = "héllo";

let n : i32 = s.length();                       // 6 bytes (UTF-8 — `é` = 2)
if (s.isEmpty()) { /* false */ }
if ("   ".isBlank())   { /* true — only whitespace */ }
```

`length()` returns the **byte** count, not the codepoint count.
For codepoint iteration, see "Character access" below.

## Slicing

```axle
let s : string = "hello world";

let hello : string = s.substring(0, 5);          // "hello" — [start, end)
let rest  : string = s.substringFrom(6);         // "world"
```

Both throw `IndexOutOfBoundsException` on out-of-range indices.

## Trimming and case

```axle
"  hello  ".trim()        // "hello"
"  hello  ".trimStart()   // "hello  "
"  hello  ".trimEnd()     // "  hello"

"AxLe".toLowerCase()      // "axle"
"AxLe".toUpperCase()      // "AXLE"
```

## Search

```axle
let path : string = "/usr/local/bin/axle";

path.startsWith("/usr")                // true
path.endsWith("/axle")                 // true
path.contains("local")                 // true
path.indexOf("/")                      // 0     (first match)
path.lastIndexOf("/")                  // 14    (last match)
path.indexOf("nope")                   // -1    (sentinel)
```

`indexOf` / `lastIndexOf` return `-1` when the substring is absent.

## Transformation

```axle
"hello, world".replace(",", ";")       // "hello; world"
"ab".repeat(3)                         // "ababab"
"hello".reverse()                      // "olleh"   (codepoint-aware reverse)
```

`replace` substitutes every occurrence. There's no
"first-only" variant — use `indexOf` + slicing if needed.

## Character access

`charAt(i)` returns the **codepoint** at byte index `i`, or `-1`
if `i` is past the end :

```axle
let s : string = "AB";
let a : i32 = s.charAt(0);                       // 65
let b : i32 = s.charAt(1);                       // 66
let z : i32 = s.charAt(2);                       // -1
```

To iterate **codepoints** (not bytes) safely, walk via `charAt`
and your own index — UTF-8 boundary handling is up to you today.

### Classifying a codepoint

A codepoint is just an `i32`, so a `match` with range patterns reads
the character classes directly — name the categories with an `enum`
and let the arms map each ASCII range to a variant :

```axle
enum CharClass {
    Digit,
    Upper,
    Lower,
    Other,
}

fn classify(c : i32) : CharClass {
    return match c {
        48..=57  => CharClass::Digit,    // '0'..'9'
        65..=90  => CharClass::Upper,    // 'A'..'Z'
        97..=122 => CharClass::Lower,    // 'a'..'z'
        _        => CharClass::Other,
    };
}
```

`match` is an expression and the enum match is exhaustive thanks to
the `_` arm; the named variants make a downstream `match cls { … }`
read far better than juggling raw code ranges at every call site.

## Padding

```axle
"42".padStart(5, 48)                              // "00042" (48 = '0')
"42".padEnd(5, 32)                                // "42   " (32 = space)
```

The pad character is a Unicode codepoint (`i32`).

## Parsing

```axle
use std::text;

fn readNumbers() : i32 ! ParseException {
    let n   : i32  = text::parseI32("42");
    let big : i64  = text::parseI64("1234567890123");
    let f   : f64  = text::parseF64("3.14");
    let b   : bool = text::parseBool("true");
    return n;
}
```

`parseXxx(s)` throws `ParseException` if `s` doesn't represent a
value of the target type.

## Conversion to string

```axle
let n : i32     = 42;
let f : f64     = 3.14;
let b : bool = true;

let s1 : string = n.toString();                   // "42"
let s2 : string = f.toString();                   // "3.14"
let s3 : string = b.toString();                   // "true"
```

`toString()` is defined on every primitive ; the output format
matches the usual forms (`"42"`, `"3.14"`, `"true"`).

## Concatenation

`+` on strings is left-to-right concat :

```axle
let name : string = "Alice";
let id   : i32    = 7;
let line : string = "user " + name + " id=" + id;
// "user Alice id=7"
```

`+` with a mixed left-side primitive **does** work : the left
operand is stringified when one operand is `string`.

```axle
let n  : i32    = 42;
let s  : string = "n=" + n;                       // "n=42"
let s2 : string = n + " is the answer";           // "42 is the answer"
```

Caveat — for long iterative concat, use `StringBuilder` :

## Building strings — `StringBuilder`

```axle
use std::text::StringBuilder;

fn buildCsv(rows : ArrayList<i32>) : string {
    let sb : StringBuilder = new StringBuilder();
    let i : i32 = 0;
    while (i < rows.size()) {
        if (i > 0) { sb.append(","); }
        sb.appendI32(rows.get(i) ?? 0);     // in range — never null
        i = i + 1;
    }
    return sb.toString();
}
```

API surface :

| Method | Effect |
|---|---|
| `append(s)` | append a string |
| `appendChar(c)` | append a codepoint (`i32`) |
| `appendI32(v)` / `appendI64(v)` | append an int |
| `appendF64(v)` | append a float |
| `appendBool(v)` | append `"true"` / `"false"` |
| `length()` / `isEmpty()` | size queries |
| `toString()` | freeze into an immutable `string` |
| `clear()` | reset the buffer for reuse |
| `reverse()` | in-place reverse |

All `append*` methods return `self` so you can chain :

```axle
let s : string = new StringBuilder()
    .append("[")
    .appendI32(42)
    .append(", ")
    .appendF64(3.14)
    .append("]")
    .toString();
```

`StringBuilder` is O(n) for n total characters ; iterative `+`
on `string` is O(n²). Use the builder for loops with more than a
handful of iterations.

A `string` carries its byte length in a header just before the
bytes, so `length` and `byteAt` are O(1) (a header read, not a
scan). The O(n²) of iterative `+` is therefore purely the repeated
copying of the growing left operand — not a length recomputation —
which is exactly what `StringBuilder` amortises away.

## JSON

```axle
use std::text::json;

fn buildPayload(name : string, age : i32) : string {
    let sb : StringBuilder = new StringBuilder();
    sb.append("{\"name\":");
    sb.append(json::jsonQuoteString(name));     // produces `"Alice"` with quotes
    sb.append(",\"age\":");
    sb.appendI32(age);
    sb.append("}");
    return sb.toString();
}

fn isValid(payload : string) : bool {
    return json::jsonValidate(payload);
}
```

`std/text/json` exposes :
- `jsonValidate(text)` — `true` iff `text` is valid JSON.
- `jsonQuoteString(s)` — wraps `s` in JSON-escaped quotes
  (`"hi"` → `"hi"` with quotes ; embedded `"` becomes `\"`).
- `jsonEscapeString(s)` — escapes `"` / `\` / control chars without
  adding outer quotes.
- `jsonI64ToString(v)` / `jsonF64ToString(v)` — JSON-compliant
  numeric formatting (`NaN` / `Inf` → `"null"`).

`std/text/json` validates and escapes ; it does not parse into a
document tree. For value extraction, run a `Pattern` (regex) over
the raw text, or keep the payload flat enough to slice by hand.

## Regex

`std::text::regex` (alias `std::regex`) is a `Pattern` / `Matcher`
API : compile a `Pattern` once, reuse it, and `close()` it when
done (it holds a registry slot, so pair it with `defer`).

```axle
use std::text::regex::Pattern;

fn extractDigits(s : string) : string ! IllegalArgumentException, IOException {
    let p : Pattern = new Pattern("[^0-9]");
    defer p.close();
    return p.replaceAll(s, "");          // strip everything non-digit
}
```

| Method | Effect |
|---|---|
| `matches(s)` | whole-string test (anchored at both ends) |
| `find(s)` | `true` if the pattern occurs anywhere in `s` |
| `replaceAll(s, repl)` / `replaceFirst(s, repl)` | rewrite matches |
| `split(s)` | pieces of `s` between matches, joined by `\n` |
| `matcher(s)` | a `Matcher` cursor for iterating matches and reading capture groups |

The constructor throws `IllegalArgumentException` on a bad
pattern. Syntax is the Rust `regex` crate's — no backreferences or
lookaround.

## Encoding helpers

```axle
use std::text::encoding;

fn roundTrip() : string ! ParseException {
    let bytes : string = encoding::base64Encode("Hello");   // "SGVsbG8="
    let plain : string = encoding::base64Decode(bytes);     // "Hello"

    let hex : string = encoding::hexEncode("AB");           // "4142"
    let back : string = encoding::hexDecode(hex);           // "AB"
    return plain;
}
```

The *encode* direction never fails ; the *decode* direction throws
`ParseException` on malformed input (a bad base64 symbol, an odd-length
hex string, bytes that aren't valid UTF-8), so `base64Decode` /
`hexDecode` must sit in a function that lists `! ParseException` or
wraps the call in a `catch`.

## URLs

```axle
use std::text::url;

let escaped : string = url::urlEncode("hello world&foo=bar");
// "hello%20world%26foo%3Dbar"

let raw : string = url::urlDecode("a%20b");
// "a b" — throws ParseException on a malformed escape
```

## Hashing

```axle
use std::text::hashing;

let h : i64 = hashing::hashString("hello");      // FNV-1a, deterministic across runs
let c : i64 = hashing::hashCombine(h, hashing::hashI64(42));
```

These are fast **non-cryptographic** hashes. For integrity
checksums (CRC-32, Adler-32), see `std/text/checksum` — neither
module substitutes for a cryptographic hash.

## Patterns

### Splitting

`Pattern.split` cuts a string on every match and returns the
pieces joined by `'\n'` — feed that to a line-by-line consumer :

```axle
use std::text::regex::Pattern;

fn splitCsvLine(line : string) : string ! IllegalArgumentException, IOException {
    let comma : Pattern = new Pattern(",");
    defer comma.close();
    return comma.split(line);            // "a,b,c" → "a\nb\nc"
}
```

For single-character separators, an `indexOf` + `substring` loop
also works — collect the pieces into an `ArrayList<string>`.

### Joining

```axle
fn join(parts : ArrayList<string>, sep : string) : string {
    let sb : StringBuilder = new StringBuilder();
    let i : i32 = 0;
    while (i < parts.size()) {
        if (i > 0) { sb.append(sep); }
        sb.append(parts.get(i) ?? "");      // in range — never null
        i = i + 1;
    }
    return sb.toString();
}
```

### Formatting numbers with padding

```axle
fn formatI32Padded(v : i32, width : i32) : string {
    return v.toString().padStart(width, 48);     // 48 = '0'
}
```

## Common pitfalls

### `==` instead of `equals`

```axle
let a : string = "hello";
let b : string = "hello";
if (a == b) { /* may be false depending on interning */ }
```

Use `a.equals(b)`.

### Mixing `length()` and codepoints

```axle
let s : string = "café";
let n : i32 = s.length();                        // 5 — `é` is 2 bytes !
```

`length()` is byte count. If you need codepoint count, walk via
`charAt` until you hit `-1` — there's no direct codepoint-length
method yet.

### Iterative `+` in a loop

```axle
// BAD — quadratic.
let s : string = "";
for (i of 0..1000) { s = s + " " + i; }

// GOOD — linear.
let sb : StringBuilder = new StringBuilder();
for (i of 0..1000) { sb.append(" ").appendI32(i); }
let s : string = sb.toString();
```

## See also

- [`std/text` reference](../stdlib/reference/text.md) — full string surface
- [`std/text/json` reference](../stdlib/reference/text_json.md) — JSON helpers
- [`std/text/regex` reference](../stdlib/reference/text_regex.md) — regex API
- [Collections § HashMap word counter](./collections.md) — practical string keys
- [Concept index](../language/concept-index.md) — every string / text concept cross-linked
