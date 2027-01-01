# Types — primitives, strings, composites, generics, SIMD

**What.** The catalogue of types a program can write, how each is spelled, and which are values or references.

**Why.** A *value* is copied field by field and stored inline (a field that is itself a reference is copied as a reference, see [`classes-and-structs.md`](classes-and-structs.md#structs)); a *reference* is shared by address and released once. Conversion, nullability and array rules follow from that split.

**How to read it.** Find the spelling in the map, then the rule that governs it.

| Spelling | Kind | Where |
|---|---|---|
| `i8`…`i64`, `u8`…`u64`, `f32`, `f64`, `bool`, `char` | value | [Primitives](#primitives) |
| `string` | reference to immutable text | [String literals](#string-literals) |
| `i32<0..28>` | value | [Bounded integers](#bounded-integers) |
| `T \| null` | follows `T` | [Opt-in nullable](#opt-in-nullable) |
| `T[N]`, `(A, B)`, `Range<T>` | value | [Composite](#composite) |
| `T[]` | heap buffer | [Composite](#composite) |
| `struct`, `enum` | value | [`classes-and-structs.md`](classes-and-structs.md), [`enums-and-matching.md`](enums-and-matching.md) |
| `class`, trait name, `Shared<T>`, `Weak<T>` | reference | [`classes-and-structs.md`](classes-and-structs.md), [`traits-and-generics.md`](traits-and-generics.md) |
| `(A, B) => R`, `extern "C" (A) => R` | function values | [`concurrency-and-closures.md`](concurrency-and-closures.md), [`interop-and-crates.md`](interop-and-crates.md) |
| `ptr`, `ptr<T>` | raw address, `unsafe` to use | [`interop-and-crates.md`](interop-and-crates.md) |
| `f32x4`, `i32x8`, … | value | [SIMD](#simd-partial) |
| `Future<T>`, `Thread` | handle | [Composite](#composite) |

## Types

### Primitives
- `i8`, `i16`, `i32`, `i64`
- `u8`, `u16`, `u32`, `u64`
- `f32`, `f64`
- `bool`, `char`, `string`

The unsigned four are the same widths read without a sign bit, and the whole of
their difference is which instruction an operation on them selects: `udiv` over
`sdiv`, `lshr` over `ashr`, an unsigned comparison over a signed one, `zext`
over `sext`. Array lengths and indices remain `i64`; there is no `usize`, and a
name no table resolves (such as `usize`) is refused as an undefined type
(**E0014**).

#### Mixing widths and signs

**Signed and unsigned do not mix in an operator.** `a + b`, `a < b`, `a & b` with one of each is
[E0037](../errors/codes/types-and-members.md), and a cast on one side says which reading was meant.

Assignment, arguments and returns follow the conversion rule instead: a value flows into a slot when
the conversion loses nothing, so `u32 → i64` and `u8 → i16` are implicit and `u32 → i32` is not (see
[Numeric conversions](#numeric-conversions-as)).

Shift counts are exempt (`x << n` types as `x`), and mixing an integer with a float is unchanged
(`u32 + f64` is `f64`).

`>>` follows the type: it keeps the sign on a signed value and shifts in zeros on an unsigned one.
`>>>` is the logical shift whatever the operand, which is what the second spelling is for.

A shift count past the shifted type's width wraps into it (`n & 31` on a 32-bit value) rather than
yielding an undefined result — the rule, and why a literal count is refused instead, is in
[expressions](expressions-and-control-flow.md#operators).

`-x` on an unsigned type is [E0038](../errors/codes/types-and-members.md) — use `~x`, or `0 - x`.

#### How a literal takes its type

There is no literal suffix.

A literal takes the type of the slot it flows into — a declared type, a call argument, a vector
lane, an operand written against a typed value — so `n != 4000000000` compares two `u32`s,
`xs.add(1)` on an `ArrayList<u32>` passes a `u32`, and `let x : u8 = 300;` is rejected for being
outside `[0, 255]`.

`-85` is one such literal and not a negation applied to `85`, which is what makes
`let x : i8 = -85;` and `i64`'s own minimum writable.

**A whole expression between literals is one such value too.** `let a : i8 = 1 + 1;`,
`let b : u8 = 200 + 50;`, `let c : u32 = ~0;` and `let d : i64 = 2147483647 + 1;` all take the
declared type, because the slot's type reaches every literal under the arithmetic and bitwise
operators (a comparison, a logical operator and a range are not among them — their result is not the
operand type, so the slot says nothing about what is under them).

A shift is the asymmetric one: the slot types the value being shifted, never the count, whose window
is its own. The count may therefore be any value: in `let m : i64 = 1 << n;` the `1` is an `i64`, as
it is in `1 << 40`.

| Where `1 << n` stands | The `1` is |
|---|---|
| a declared slot, a `return`, an argument, `x \|= 1 << n` | the type of the slot |
| beside a typed value: `flags \| (1 << n)`, `x == 1 << n` | the type the two join to: `i64`, the unsigned type, `i32` for a narrow signed one |
| nowhere that says more | `i32` |
| under a `-`, where an unsigned type is asked | `i32`, and the slot refuses it: an unsigned integer has no negative values |

The rule stops at the first *typed value*. `g + 100` where `g : i8` still
promotes to `i32` and yields 200 — the promotion already accepts the literal,
and typing it `i8` would silently make the answer -56. Making literals usable
must not re-answer arithmetic that already works.

**A constant expression that does not fit its slot is refused**, while the same operation over
values wraps at run time: `let x : i8 = 100 + 100;` is [E0001](../errors/codes/types-and-members.md)
naming the constant expression and its value, while `x + y` on two `i8` values holding 100 is -56.

The asymmetry is the point of a declared type — it is a claim about every value that reaches the
slot, and a value the compiler computes itself is one it can hold to that claim. Only the innermost
overflow is reported: in `100 * 2 - 1` the 200 is the mistake and the 199 its consequence.

The stdlib generics instantiate over them: `ArrayList<u32>`, `HashMap<u64, V>`, `HashSet<u8>`. Each
unsigned width has its own ABI dimension rather than sharing the signed one it has the same size as,
so a body compiled for `u32` compares, divides and prints its elements as unsigned.

With no context at all, a literal picks the narrowest of `i32`, `i64`, `u64` that holds it — `u64`
is on that ladder because it is the only type that holds `[i64::MAX + 1, u64::MAX]`.

A primitive is non-null *by itself*; nullability is opt-in through the
distinct union type `T | null` (see below), which works over every
primitive — a value primitive (`i32`, `f64`, …) wrapped in `T | null`
carries a present flag so a stored `0` is never confused with `null`.

### String literals

A `string` literal has two interchangeable spellings that lex to the **same**
token — the double-quote form and the backtick form:

```axle
let a : string = "hello";
let b : string = `hello`;             // identical token to "hello"
```

Both support `${…}` **interpolation** — the embedded expression is evaluated
and rendered inline:

```axle
let n : i32 = 42;
println("the answer is ${n}");
println(`the answer is ${n}`);   // same result
```

The only difference: a backtick literal additionally **spans newlines**, so a
multi-line template keeps its line breaks verbatim.

**The lexer finds the holes, the parser reads them.** One string is one token, whose
parts are plain text and holes:

```text
"a\t${x + 1} \${y}"
   │ axle_lexer: a bare `${` opens a hole, an escaped `$` does not
   ▼
Plain("a⇥")  Hole { code: "x + 1", written: 6..11 }  Plain(" ${y}")
   │ axle_parser: a second lexer and parser read the code
   ▼
StringInterpolation [ Literal, Expression, Literal ]
```

Only the lexer can tell `\$` from `$`: once the escapes are read, both are a dollar.

**A hole is read in the enclosing file's coordinates.** The second lexer and parser
count from zero, so the hole's tokens are moved to where the hole was written, and
its nodes take their ids from the enclosing parser's counter. A diagnostic about
`${user.nmae}` underlines that name, whatever precedes it in the string.

**The code of a hole is written as anywhere else**, with one exception: the quote of
the string around it takes a backslash, or it would close the string.

| Written | The hole holds |
|---|---|
| `` `${words.join("\n")}` `` | `words.join("\n")` |
| `"${words.join(\"\n\")}"` | `words.join("\n")` |

In the second form a byte of the code is no longer a byte of the file, so an error in
it underlines the whole hole: coarse and true, rather than precise and wrong.

**A hole holds one expression, whole.** `"${a b}"` is refused at `b`: an expression
parser stops where its expression ends, and anything after it would leave the program
unread.

**A hole ends at the `}` that closes it.** A `}` inside a string, character or
template literal written in the hole, or one that closes a brace the hole itself
opened, belongs to the expression: `` `${ f("}") }` `` is one hole.

**An escape names a character or is refused**, so a typo never becomes text:

| Escape | Stands for | Written in |
|---|---|---|
| `\n` `\t` `\r` `\0` | line feed, tab, carriage return, NUL | every literal |
| `\\` `\"` | the character itself | every literal |
| `\$` `` \` `` | the character itself; `\${` is the text `${`, not a hole | a string |
| `\'` | `'` | a `char` |
| `\u{…}` | the character of that hexadecimal code; a surrogate or a code past `10FFFF` names none | every literal |

**A `"…"` string and a `char` end on their line.** A missing quote is reported on
the line that lacks it, and the lines after it are read as they were written. It
also keeps a line break out of a `"…"`, where its bytes would be the checkout's
(LF or CRLF) and not the author's: `"\r\n"` says which one is meant.

### Methods on primitive values

A primitive answers about itself. `x.sqrt()`, `n.abs()`, `a.min(b)`,
`s.toI32()`, `v.toHex()` are the ordinary way to reach these operations —
no import, no qualifier, and the chain reads in the order it happens:
`x.abs().sqrt()`.

The receivers that admit methods are `string`, `i32`, `i64`, `f32`, `f64`,
`bool`, `char` and the four unsigned widths (`u8` / `u16` / `u32` / `u64`).
A width absent from the table below (an unsigned width's `abs`, an `i8` /
`i16` receiver) is a `method not found`: the receiver is offered only when a
row names it.

| Receiver | Methods |
|---|---|
| `string` | `isEmpty` `isBlank` `substring` `substringFrom` `trim` `trimStart` `trimEnd` `toLowerCase` `toUpperCase` `startsWith` `endsWith` `contains` `indexOf` `lastIndexOf` `replace` `repeat` `concat` `reverse` `equals` `equalsIgnoreCase` `compareTo` `charAt` `charCodeAt` `byteAt` `padStart` `padEnd` `hashCode` `toI32` `toI64` `toF64` `toBool` — plus the `.length` (codepoints) and `.byteLength` (octets, a header read with no call) properties |
| `f64` | `sqrt` `pow` `cbrt` `exp` `ln` `log2` `log10` `sin` `cos` `tan` `asin` `acos` `atan` `sinh` `cosh` `tanh` `floor` `ceil` `trunc` `round` `abs` `sign` `min` `max` `isNaN` `isFinite` `isInfinite` `truncToInt` `floorToInt` `ceilToInt` `toString` |
| `f32` | the whole `f64` list above, at the narrower width |
| `i32` | `abs` `absChecked` `min` `max` `toHex` `toBin` `toOct` `toString` |
| `i64` | `abs` `absChecked` `min` `max` `toHex` `toBin` `toString` |
| `u8` `u16` `u32` `u64` | `min` `max` `toHex` `toBin` `toString` |
| `char` | `toI32` `toString` `isDigit` `isWhitespace` `toUpperCase` `toLowerCase` |
| `bool` | `toString` |

Every integer width (`i8` … `u64`) also carries the intent methods `wrappingAdd/Sub/Mul/Neg`, `saturatingAdd/Sub/Mul` and `checkedAdd/Sub/Mul` ([overflow](expressions-and-control-flow.md#integer-overflow-wraps-and-one-switch-says-so)). So `i8` has `wrappingAdd` and no `min`.

**The return type is the method's, not the receiver's.** `x.round()` on an
`f64` yields `i64`; `x.isNaN()` yields `bool`; `n.toHex()` yields `string`.

**A throwing method carries its contract to the call site.** `s.toI32()`
throws `ParseException` and `n.absChecked()` throws `ArithmeticException`, so
the caller needs a `try` or a matching `!` clause — exactly as for a
written-out call.

**The receiver decides the width**, so a name needs no width suffix — one
`abs` covers `i32` and `i64`. It also means the receiver is where a width is
chosen: `(1).max(99999999999)` reads its untyped literal
receiver as an `i32` and truncates the argument. Type the receiver when the
value needs the wider one — `let lo : i64 = 1; lo.max(99999999999)`.

**A numeric literal receiver needs parentheses.** `1.0.sin()` lexes the
second dot into the number; `(1.0).sin()` is the spelling.

**What has no receiver to invent stays a free function** of `std::math`:
`math::pi()`, `math::e()`, `math::tau()`, `math::atan2(y, x)`,
`math::hypot(x, y)`, `math::sinCos(x)`, `math::absF32(x)`, and the type
bounds — `math::i32Min()`, `math::i64Max()`, `math::f64PositiveInfinity()`,
`math::f64NotANumber()`, … Those are functions rather than constants because
Axle has no type-associated constant to hold them.

The implementations these methods resolve to are `__`-prefixed and live
outside the user namespace, so a bare `sqrt(x)` is **E0002** — that name
genuinely does not exist there rather than being shadowed.

### Numeric conversions (`as`)
```text
value of type S flows into a slot of type T
   │
   ├─ every S value fits T ──────► implicit
   └─ otherwise ─────────────────► written by hand
          as T           truncates, wraps or saturates, checks nothing
          T::from(x)     `T | null`
          T::clamp(x)    nearest bound
          T::exact(x)    traps
          narrowChecked<T>(x)   traps (integer source)
```

**Which conversions are implicit.** One table answers for every context
(`HirType::conversion`, `crates/0-base/axle_hir_core/src/ty/numeric/conversion.rs`): a
conversion is *lossless* when every value of the source is a value of the target,
and a lossless one needs no spelling — in a `let`, an argument, a `return`, a
ternary or a `match` arm.

| from → to | implicit |
|---|---|
| same-sign widening (`i8 → i64`, `u16 → u32`) | yes |
| unsigned into a wider signed (`u8 → i16`, `u32 → i64`) | yes |
| integer into a float that holds it exactly (`i32 → f64`, `i16 → f32`, `u32 → f64`) | yes |
| `f32 → f64` | yes |
| any narrowing, any sign change at equal width (`i64 → i32`, `u32 → i32`) | no |
| integer into a float that would round (`i32 → f32`, `i64 → f64`) | no |
| float into an integer, `f64 → f32` | no |

A lossy conversion is **never** implicit, at a call or a `return` as much as at a `let`; the site
says which loss it means with `as`, `T::clamp`, `T::from` or `T::exact`.

The two branches of a ternary or the arms of a `match` meet on the type both reach without loss
(`c ? 1 : x` with `x : i64` is an `i64`), and a pair with no such type is refused.

A literal beside an **unsigned** integer takes that integer's type; beside a signed one it keeps its
own, so `s + 100` on an `i8` is an `i32` and yields 200, never a wrapped `-56`, and storing it in an
`i8` needs `as`.

`x as T` is the explicit "I force it": it converts between numeric types
(integer widen / narrow, int→float, float widen / narrow) and between `char` and
an integer, whatever is lost. It truncates, wraps or saturates as described
below and checks nothing. `'a' as i32` is the same 32 bits; `n as char` may name
no code point (use `char::from(n)` for that).

#### Checked conversions, written on the target

The target type names the conversion, and the three spellings differ in what a
value the target cannot hold becomes:

| spelling | type | a value that does not fit |
|---|---|---|
| `T::from(x)` | `T \| null`, always | `null` |
| `T::clamp(x)` | `T` | the nearest bound of `T` |
| `T::exact(x)` | `T` | a trap (`axle_panic_narrow`, naming the value and the window) |

`T` is an integer type (`char` too, for `from`). `x` is an integer or, for `from` and `clamp`, a
float; `T::exact` of a float is **E0819**, since a fraction is no integer.

For a float, `T::from(f)` is `null` for a NaN, an infinity, a fraction and a value past the window,
and `T::clamp(f)` is the saturating float→int conversion (a NaN reads as `0`). `char::from(n)` is
`null` for a number that is no Unicode scalar value: negative, past `U+10FFFF`, or a surrogate.

The type of `T::from` never depends on a proof. When the interval analysis shows
the operand inside `T`'s window the runtime test is dropped (the kernel's
`value_verdict` decides, the same engine every conversion check asks), but the
result stays `T | null`. `T::exact` is `narrowChecked<T>(x)` written on the target
and shares its three verdicts; a source `T` holds whole is a plain conversion.

An integer type also offers its bounds, `i32::MIN` and `i32::MAX` (and for every width), as
constants of that type, and a character its code point, `c.code` (a `u32`).

A member a primitive type does not have is **E0816**, a conversion given other than one argument
**E0817**, one written on a type that is not an integer **E0818**, and a non-numeric operand (a
`string`, a `bool`, a `char`, a nullable) **E0815**: `char` is a target of `from`, never a source of
any of the three.

A **widening** reads the source the way its type is declared: `zext` from
an unsigned type, `sext` from a signed one. An `enum` operand is read at
its **backing** width and by that type's signedness, so `enum E as u8 { B = 200 }` gives `E::B as i32 == 200` and a signed repr keeps sign-extending.

A **narrowing** is refused when sema can prove no value of the target's width is the operand —
`300 as i8` (E0001), and the same through an immutable binding.

The window is the width read *either way*, so a byte pattern (`0xFF as i8`) loses nothing and is
accepted, as is any operand whose range sema cannot bound: `as` truncates there, which is what it is
for.

The proof comes from the same range inference bounds-check elision reads
([`../sema/typing/bounds-analysis.md`](../sema/typing/bounds-analysis.md)), so it follows an
immutable `let` and stops at a `var` (whose range would need invalidating on every write).

`narrowChecked<T>(x)` is the other narrowing: it **asserts** rather than truncates.

Where `as` names a width and takes whatever arrives, this compares against `T`'s own range and traps
(`axle_panic_narrow`, naming the value and the window) on anything else — so `narrowChecked<u8>(-1)`
aborts where `-1 as u8` deliberately wraps to 255.

Sema decides which of three things it becomes: an operand it proves fits emits no check at all, one
it proves never fits is a compile error, and everything between carries the runtime compare. A
target that holds every value of the source is refused too — a check that cannot fire is not one.

The name is reserved (E0003).

An **implicit** float→int conversion is rejected (**E0001**) — it is lossy, and the rounding it
would take has to be named at the site. Two spellings name it, besides `T::from` / `T::clamp` above.

`x as i32` is the explicit, truncating one (`CastKind::FloatToInt`): it rounds toward zero and
saturates out of range. The method family on the value names the other three roundings: `x.round()`
(nearest), `x.truncToInt()` (toward zero), `x.floorToInt()`, or `x.ceilToInt()`.

These return `i64` and are **total**: an out-of-range value saturates to the `i64` bound and `NaN`
maps to `0` (they lower through the saturating `llvm.fptosi.sat` intrinsic).

Integer division by zero is an **error**: a literal `x / 0` is rejected at compile time (E0019), and
a non-literal divisor that turns out to be zero traps at runtime.

Float `/` and `%` follow **IEEE-754** and never trap or raise E0019: `1.0 / 0.0` is `+Inf`,
`-1.0 / 0.0` is `-Inf`, `0.0 / 0.0` and `x % 0.0` are `NaN`. A program that needs a float divisor
checked tests it itself.

Under `@float(fast)` (`FpMode::Fast`, which stamps `nnan` / `ninf`) a division whose result is
`±Inf` or `NaN` is undefined: the guarantee above holds only under the default and `strict` /
`contract` modes.

A `i64 ↔ ptr<T>` cast, a `ptr<A> → ptr<B>` reinterpret, and a dynamic `array → ptr` decay are
**raw-pointer** operations: they are rejected outside an `unsafe { … }` block with **E0707** (as are
`&x` and dereferencing a `ptr<T>`).

Managed handles (`Shared<T>`, `Weak<T>`) and class up/downcasts carry no raw `ptr` and need no `unsafe`.
See [`interop-and-crates.md`](interop-and-crates.md) and [`../memory/philosophy.md`](../memory/philosophy.md) §"Raw pointers are
confined".

### Bounded integers
- `i32<0..28>` is an `i32` slot that holds `0` through `27`; `i32<0..=27>` spells the same window
  inclusively.
  - Every integer primitive (`i8` … `u64`) takes one.
  - A bound is an integer literal (`-3` included) or the name of a top-level integer constant; the
    bounds are read the way a range pattern's are, not as expressions, so the closing `>` is never a
    comparison.
  - A `<` after an integer type opens a window only when `bound ..` or `bound ..=` follows it, which
    keeps `x as u8 < limit` a comparison.
- **A window belongs to a slot, never to a value.** It types a parameter, a local, a field or a
  return value.
  - An expression always reads as its base integer (`HirExpr::new` peels it), so arithmetic,
    comparison and indexing are the base type's; `x + 1` on an `i32<0..10>` is an `i32`.
  - The analysis reads the window off the slot's declaration, so a bounded field reads as its
    window: `cells[c.slot]` with `slot : i32<0..4>` over four cells needs no check, and `var a : i32<0..4> = c.slot;` needs no proof.
  - A window excluding `0` is not read that way, because a field starts at zero before any store
    reaches it, so the access keeps its check.
  - A window written anywhere no store checks it — a type argument, an array element, a pointee, a
    function type's parameter, the payload of a nullable — is refused (**E0809**).
- **A window is a contract the compiler proves, never a check it runs.** A function taking `v : i32<0..28>` is guaranteed to receive `0` through `27`, so every boundary with a declared type (a
  `let`, an assignment, an argument — direct, method, constructor, a `super(…)` call or through a
  function value — a struct field, a `return`, the tail of a function body) goes through
  `window_store::check_into_window`, and the store is accepted only when the interval analysis
  proves the value inside the window.
  - The value is stored as is when lowering proves it, refused when it is a constant outside the
    window (**E0808**), and otherwise marked as an unproven store; the window proof then withdraws
    the marker when the interval analysis shows the value fits, and every marker left is **E0820**
    (`the value stored here is not proven to be inside i32<0..28>`) — at compile time, in `axle check` and live in the editor, never as a trap at run time.
  - The proof reads no optional pass, so it holds at `-O0` as at every level
    ([`../sema/analyses/value-range.md`](../sema/analyses/value-range.md#declared-windows--a-premise-and-its-proof)).
- **What proves a store is a guard.** `if (x >= 0 && x < 28) { let a : i32<0..28> = x; }`, an early
  exit on the opposite test (`if (x < 0 || x >= 28) { return 0; }`), a ternary under a guard, `x % 28` once `x >= 0` is proven, `x.min(27).max(0)`, and a read of another bounded slot (a bounded
  local or parameter, or a call of a function whose result is bounded) all do.
  - A guard on a field, or on a parameter the body overwrites, does not.
  - There is no escape hatch that skips the proof: the explicit forms are a guard, or a plain
    conversion (`i32::from(x)`, `i32::exact(x)`) followed by one.
  - `x as i32<0..28>` is refused (**E0821**), because a cast would put a value into the contract
    unproven.
- **A compound store is the same store.** `x op= v` on a bounded slot is rewritten as `x = x op v` (target limited to a plain path to a binding or field); `++` / `--`, and a compound assignment whose target is not such a path, are refused (**E0809**) with that spelling as the hint.
- Refused at sema: an empty window (`i32<5..5>`, **E0805**), a bound outside the base type's values or not an integer constant (**E0806**), a window on a non-integer (`f64<0..1>`, **E0807**). Limits: a window is not a `match` pattern or a type-argument position; a bounded parameter or result of an `extern` declaration or an `extern "C"` export is refused (**E0822**), as is a field of an `extern "C"` record (**E0749**), because a foreign caller is not held to the window.

### Opt-in nullable
- `T | null` (with flow-sensitive narrowing — see [`../sema/typing/nullable-narrowing.md`](../sema/typing/nullable-narrowing.md)). `| null` is the sole nullable marker; `T?` is **not** a type form. Which representation a `T` gets follows one question — **is it pointer-shaped**:
  - **pointer-shaped** (`string`, a class, an exception, a trait, the heap wrappers) → an opaque pointer, with the null pointer as the sentinel;
  - **anything else** (the value primitives, the inline aggregates — a tuple, a static array, a function value — and the value types, a `struct` or an `enum`) → a tagged `{ present, value }` pair, because an inline value has no bit pattern to spare, so the value space keeps its full range.
- A value type or an inline aggregate that **owns a resource** — a `struct`, a tuple or a `T[N]` holding a `string`, an object, a `Shared` / `Weak` handle or an array — is refused (**E0001**): the tagged form carries no teardown, and releasing the payload would have to be conditioned on the present flag. Make it a `class` when it must be nullable; a class reference is nullable through the null pointer.
- **Comparison is direct.** `x == v` / `x != v` / `x < v` … on a `T | null` need no `??`: `null` is never equal to a concrete value (`null != v` is `true`) and satisfies no ordering (`null > v` is `false`). String `| null` compares by content, like bare `string`.
- **`x ?? fallback`** yields `fallback` when `x` is `null`, else the unwrapped value.
- **`x?.field` / `x?.method(args)`** short-circuit to `null` when `x` is `null`, else read the field / call the method; the result is `R | null`.

### Composite
- `T[N]` — fixed-size array.
  - Indexing is **runtime bounds-checked** when sema cannot prove the index in range: codegen emits one unsigned compare (`icmp uge idx, N`) that traps on an out-of-bounds access.
  - When sema proves the index is always in range, the guard is elided and the access costs nothing.
- `T[]` — dynamic / heap array.
  - The buffer carries a `[ capacity | length ]` header and an unprovable index traps via a runtime length-compare (`axle_panic_oob`).
  - A constant-count buffer checks against its compile-time size.
- `(T, U)` — tuples. Read by position (`t.0` / `t.1`), bound several names at
  once with `let (a, b) = t;` — `var (a, b) = t;` makes every name
  writable, the syntax having no per-name marker — and, when the *type* named
  its positions, read by name.
  - `fn clientSize() : (w: i32, h: i32)` makes `size.w` legal beside `size.0`.
  - **A name is a reading aid over a position, not part of the type**:
    `(w: i32, h: i32)` and `(i32, i32)` are the same type, assignable in both
    directions, and a caller need not repeat the names to hold the value.
    A name that no position of the type carries is `E0016`.
  - A destructuring binding evaluates its initialiser exactly once, and binds
    by position — the names it uses are the author's, not the type's. A list
    that does not cover the tuple is `E0755`; a non-tuple initialiser is
    `E0754`.
- `a..b` / `a..=b` — ranges, used as the iterable of `for … of` (see
  [expressions](expressions-and-control-flow.md)).
  - A range is also a **value** and a **type**: `Range<T>` is writable on a parameter, a field, a
    local or a return, so `fn sum(r : Range<i32>)` and `struct Span { bounds : Range<i32>; }` are
    legal.
  - A range value is laid out as `{ start, end, inclusive }` and reads back through those three
    names (`r.start`, `r.end`, `r.inclusive`); they are read-only.
  - `for (i of r)` over a held range is an `if` on `r.inclusive` over two counted loops, `r.start ..= r.end` and `r.start .. r.end`, written once by sema
    (`hir_builder/stmt/loops/for_of_range_value.rs`), so codegen keeps one loop lowering.
  - No `end + 1` is formed, so a held inclusive range whose end is its element type's maximum
    (`0..=255` over `u8`) is walked in full, like the same range written in the header.
- `Future<T>` — a claim on a value in the shared handle space: `spawn` mints a
  task or a coroutine, the compiler's choice ([`../concurrency/spawn-backing.md`](../concurrency/spawn-backing.md)). Consumed
  with `await`, probed with `.isAlive()`.
- `Thread` — the handle of an OS thread, and a type of its own: `Thread::run(f, args…)` mints a started one, `Thread::create(f, args…)` one that `t.run()`
  starts; `t.join()` consumes it, `t.isAlive()` probes it. A
  `Future<T>` and a `Thread` do not take each other's verbs (E0719).

### Generic
- `class Box<T> { … }` / `fn id<T>(v : T) : T` — **fully monomorphised**: each distinct type
  argument produces its own instance, cached per concrete-arg tuple.
  - Any argument works (primitives, strings, user classes, nested generics); user classes do **not**
    collapse to a shared dimension.
  - A generic free function infers its type arguments from the call (`id(42)` → `T = i32`), or takes
    them explicitly with a **turbofish** (`id<i32>(…)`); a parameter inferable from no argument
    (return-type-only) is `E0603`, and a turbofish on a non-generic function is `E0608`.
- Stdlib collections (`HashMap` / `HashSet` / `ArrayList`) instantiate in your
  compilation from method bodies carried in the metadata — see
  [`../stdlib/collections.md`](../stdlib/collections.md). There is no fixed type matrix, with three refusals: an owned class element with a destructor (**E0604**), a float key in a hashing collection (**E0790**) and a nullable `struct` or `enum` element (**E0791**).
- Bounds: `<T : Trait>` on a generic class are verified at the instantiation site (E0601). On a generic function they are not checked ([`traits-and-generics.md`](traits-and-generics.md#generic-bounds-t--trait)).

### SIMD (PARTIAL)
- Vector types are written `<elem>x<lanes>`, for example `f32x4`, `f32x8` or `i32x4`. The total width, lane bits times lanes, must be 64, 128, 256 or 512 bits, so `f32x3` is not a type. The type family, its builtins and the auto-vectorise rewrite are in [`simd/`](../simd/).

### Type aliases
- `type Name = Target;` declares a named alias. Shipped end-to-end:
  lexed (`Token::TypeAlias`), parsed (`TypeAliasDecl`), and lowered to
  `HirTypeDef::Alias { target }` with `Target` resolved at sema time, so
  the alias name is usable in type annotations.
- It is **not a transparent typedef**: the alias gets its own `TypeId`
  and is a distinct type rather than a substitution for its target. It is
  not a zero-cost synonym.
- With `type Id = i32;`, `let a : Id = 5;`, `let b : i32 = a;` and `a + 1`
  are each refused with E0001.
- Codegen gives the alias a body of one field, the target's mapped type
  (`axle_codegen_lowering/src/types/decl_types.rs`): a single-field struct wrapping the
  target's layout.

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| `let x : u8 = 300;` | a literal outside the slot's range | E0001 | `compile_fail/types/unsigned_literal_out_of_range.axle` |
| `let x : i8 = 100 + 100;` | a constant expression past its slot | E0001 | none located |
| `a + b` with `i32` and `u32` | signed and unsigned in one operation | E0037 | `compile_fail/types/signed_unsigned_mix.axle` |
| `-x` on an unsigned value | unary minus on an unsigned type | E0038 | `compile_fail/types/negate_unsigned.axle` |
| `300 as i8` | a narrowing no value of the width can hold | E0001 | `compile_fail/types/narrowing_cast_literal_out_of_range.axle` |
| `let n : i32 = 3.14;` | an implicit float to int conversion | E0001 | `compile_fail/types/float_to_int_no_cast.axle` |
| `x / 0` with a literal zero | division by a literal zero | E0019 | `compile_fail/division_by_zero.axle` |
| `narrowChecked<i8>(x)` where `x` is provably 300 | a trap that always fires | E0001 | `compile_fail/types/checked_narrow_always_traps.axle` |
| `f(big)` with `big : i64` into an `i32` parameter | a lossy conversion at a call | E0001 | `compile_fail/types/narrowing_argument_is_refused.axle` |
| `return x;` with `x : i64` from an `i32` function | a lossy conversion at a return | E0001 | `compile_fail/types/narrowing_return_is_refused.axle` |
| `let f : f32 = n;` with `n : i32` | an integer an `f32` would round | E0001 | `compile_fail/types/integer_into_a_float_that_cannot_hold_it.axle` |
| `i8::from(s)` with `s : string` | a conversion of a non-number | E0815 | `compile_fail/types/from_of_a_string.axle` |
| `i32::WIDTH` | a member a primitive type does not have | E0816 | `compile_fail/types/primitive_type_has_no_such_member.axle` |
| `i32::exact(f)` with `f : f64` | an exact conversion of a float | E0819 | `compile_fail/types/exact_of_a_float.axle` |
| dereferencing a `ptr<T>` outside `unsafe` | a raw-pointer operation | E0707 | `compile_fail/unsafe/deref_read_outside_unsafe.axle` |
| `&x` outside `unsafe` | an address nothing checks | E0707 | `compile_fail/unsafe/address_of_outside_unsafe.axle` |
| `s.depth` on a tuple typed `(w: i32, h: i32)` | a name the type does not carry | E0016 | `compile_fail/tuples/label_not_declared.axle` |
| `let (a, b) = t;` where `t` has three elements | the name list does not cover the tuple | E0755 | `compile_fail/tuples/destructure_arity_mismatch.axle` |
| `let (a, b) = 5;` | a non-tuple initialiser | E0754 | `compile_fail/tuples/destructure_of_non_tuple.axle` |
| `struct S { s : string }` as the `T` of `T \| null` | a value type that owns a resource | E0001 | `compile_fail/types/nullable_owning_struct.axle` |
| `Shared<Node>[2]` or `Shape[2]` as the `T` of `T \| null` | a `T[N]` owns what its elements own | E0001 | `compile_fail/types/nullable_fixed_array_of_handles.axle` |
| `let u : usize = 1;` | a name no table resolves | E0014 | none located |
| `let x : i32<0..28> = 28;` | a constant stored outside the slot's window | E0808 | `compile_fail/types/bounded_constant_outside_its_window.axle` |
| `i32<5..5>` | a window holding no value | E0805 | `compile_fail/types/bounded_window_is_empty.axle` |
| `u8<0..300>` | a bound outside the base type's values | E0806 | `compile_fail/types/bounded_bound_outside_the_base_type.axle` |
| `f64<0..1>` | a window on a non-integer | E0807 | `compile_fail/types/bounded_window_on_a_float.axle` |
| `fn f(a : i32<0..3>[])` | a window where no store checks it | E0809 | `compile_fail/types/bounded_window_in_an_element_type.axle` |
| `let c : i32<0..28> = n;` with `n : i32` unguarded | a store no guard proves inside the window | E0820 | `compile_fail/types/bounded_local_takes_an_unknown_value.axle` |
| `n as i32<0..28>` | a cast into a bounded type | E0821 | `compile_fail/types/bounded_cast_skips_the_proof.axle` |
| `extern "C" fn f(c : i32<0..28>) : i32 { … }` | a bounded integer a foreign caller reaches | E0822 | `compile_fail/types/bounded_across_the_c_boundary.axle` |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`modules-and-imports.md`](modules-and-imports.md) — `use`, module aliases, re-exports
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
- [`enums-and-matching.md`](enums-and-matching.md) — Enums and pattern matching

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Table methods (`min`, `toString`, …) on `i8` and `i16` receivers | Not offered: neither width has a row in the primitive table; only the intent methods apply. | The rows of `NUMERIC_METHODS` in `crates/0-base/axle_hir_core/src/tables/primitive_methods.rs`. |
| `abs` on an unsigned width | Not offered by design: an unsigned value has no magnitude, so the call is `method not found` (E0015). | None: the absence is the answer. |
| A transparent type alias | `type` builds a distinct type that neither a literal nor its target converts into. | `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/alias.rs`. |
| Vector widths outside 64, 128, 256 and 512 bits | Not a type. The lane count must also be 2, 4, 8, 16, 32 or 64 (`limits::SIMD_SURFACE_LANE_COUNTS`, asked by the parser). | `parse_simd_vec_name` in `crates/2-sema/axle_sema_lowering/src/hir_builder/types/names.rs`. |

