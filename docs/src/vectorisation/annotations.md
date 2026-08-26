---
title: "Annotations reference"
description: "Every @… annotation the Axle parser recognises, what it attaches to and how the compiler reacts — from @link_name and @derive to @vectorize and @unroll."
tags: ["annotations", "attributes", "vectorize", "reference"]
---

# Annotations reference

Every `@…` form the parser recognises, what it attaches to, and
how the compiler reacts. There are two distinct annotation
flavours :

- **Loop annotations** — sit immediately above a `for` / `while` /
  `do-while` loop. They influence how LLVM vectorises / unrolls
  the loop body. The parser rejects them anywhere else.
- **Declaration annotations** — sit immediately above a `fn` /
  `extern "C" fn` / `class` / `trait`. The compiler interprets
  the ones it understands and carries unknown names through
  silently.

## Loop annotations

### `@vectorize`

```axle
fn addInto(out : i32[], a : i32[], b : i32[], n : i32) {
    @vectorize
    for i of 0..n { out[i] = a[i] + b[i]; }
}
```

Sets `llvm.loop.vectorize.enable = true` on the loop. LLVM picks
the vector width based on the host's SIMD level. See
[SIMD and auto-vectorisation](./simd.md).

### `@vectorize(disable)`

```axle
fn fold(table : i32[], n : i32) : i32 {
    let state : i32 = 0;
    @vectorize(disable)
    for i of 0..n { state = state * 31 + table[i]; }
    return state;
}
```

Forces `llvm.loop.vectorize.enable = false`. Use when the
auto-vectoriser produces strided scatter / gather code that
underperforms the scalar form.

### `@vectorize(width: N)`

```axle
fn mulInto(out : i32[], a : i32[], b : i32[], n : i32) {
    @vectorize(width: 8)
    for i of 0..n { out[i] = a[i] * b[i]; }
}
```

Pins the vector width. `N` must be a positive integer literal
and `N ≤ max_lanes(target)`; an oversized request is rejected with
`E0292`, which names the target's maximum lane count. See
[SIMD](./simd.md#vectorizewidth-n).

### `@unroll(N)`

```axle
fn total(values : i32[], count : i32) : i32 {
    let accum : i32 = 0;
    @unroll(4)
    for i of 0..count { accum = accum + values[i]; }
    return accum;
}
```

Sets `llvm.loop.unroll.count = N`. `N` must be a positive integer
literal.

## Declaration annotations

### `@link_name("symbol")`

```axle
@link_name("write")
extern "C" fn libc_write(fd : i32, buf : ptr<i8>, n : i64) : i64;
```

On a `extern "C" fn`, overrides the C-side symbol the linker resolves
against. Without it, the linker looks for the Axle identifier
verbatim. See [FFI](../interop/ffi.md).

The argument is a **string literal** ; the parser will reject
identifiers or expressions in the annotation slot.

### `@derive(Trait, …)`

```axle
@derive(Eq, Ord, Hashable, ToString, Clone)
class Point {
    x : i32,
    y : i32,
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}
```

On a `class`, asks the compiler to synthesise a standard, field-by-field
implementation of each listed trait — `Eq` → `equals`, `Ord` →
`compareTo`, `Hashable` → `hashCode`, `ToString` → `toString`, `Clone` →
`clone`. The expansion happens at parse time, so the generated methods
flow through normal lowering and stay correct as the class gains fields.
The arguments are bare trait identifiers ; an unknown name, a quoted
argument (`@derive("Eq")`), or a collision with a hand-written method of
the same name is rejected at parse time. See
[Generics and traits → `@derive`](../language/generics-and-traits.md#derive--synthesised-boilerplate)
for the full table and behaviour.

## Unknown annotations

The two annotation slots treat unknown names differently :

- **Declaration slot** (above a `fn` / `extern "C" fn` / `class` /
  `trait`) accepts a free `@Name` or `@Name(args)`. Names the
  compiler doesn't understand are not a hard error — they're
  carried through silently. The intent is forwards-compatibility :
  adding `@cfg(...)` or `@deprecated` later won't require
  rewriting every existing source file.
- **Loop slot** (above a `for` / `while` / `do-while`) accepts
  only `@vectorize`, `@vectorize(disable)`, `@vectorize(width: N)`,
  and `@unroll(N)`. Any other name in the loop slot is a parse
  error.

## See also

- [Language tour](../language/tour.md) — surface syntax overview.
- [SIMD and auto-vectorisation](./simd.md) — what `@vectorize`
  and `@unroll` actually do.
- [FFI — calling C from Axle](../interop/ffi.md) — `@link_name` in
  context.
- [Concept index](../language/concept-index.md) — every annotation on
  one page.
