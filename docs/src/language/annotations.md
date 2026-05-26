# Annotations reference

Every `@…` form the parser recognises, what it attaches to, and
how the compiler reacts. There are two distinct annotation
flavours :

- **Loop annotations** — sit immediately above a `for` / `while` /
  `do-while` loop. They influence how LLVM vectorises / unrolls
  the loop body. The parser rejects them anywhere else.
- **Declaration annotations** — sit immediately above a `fn` /
  `native fn` / `class` / `interface`. The parser collects them
  into a generic list ; sema interprets the ones it understands
  and reports unknown names as a warning.

## Loop annotations

### `@vectorize`

```axle
@vectorize
for (i of 0..n) { out[i] = a[i] + b[i]; }
```

Sets `llvm.loop.vectorize.enable = true` on the loop. LLVM picks
the vector width based on the host's SIMD level. See
[SIMD and auto-vectorisation](./simd.md).

### `@vectorize(disable)`

```axle
@vectorize(disable)
for (i of 0..n) { state = mix(state, table[i]); }
```

Forces `llvm.loop.vectorize.enable = false`. Use when the
auto-vectoriser produces strided scatter / gather code that
underperforms the scalar form.

### `@vectorize(width: N)`

```axle
@vectorize(width: 8)
for (i of 0..n) { out[i] = a[i] * b[i]; }
```

Pins the vector width. `N` must be a positive integer literal
and `N ≤ max_lanes(target)` — sema rejects oversized requests
at compile time. See [SIMD](./simd.md#vectorizewidth-n).

### `@unroll(N)`

```axle
@unroll(4)
for (i of 0..count) { accum = accum + values[i]; }
```

Sets `llvm.loop.unroll.count = N`. `N` must be a positive integer
literal.

## Declaration annotations

### `@link_name("symbol")`

```axle
@link_name("write")
native fn libc_write(fd : i32, buf : ptr<i8>, n : i64) : i64;
```

On a `native fn`, overrides the C-side symbol the linker resolves
against. Without it, the linker looks for the Axle identifier
verbatim. See [FFI](./ffi.md).

The argument is a **string literal** ; the parser will reject
identifiers or expressions in the annotation slot.

## Parser-only annotations

A few names are reserved by the lexer but only matter to specific
parser paths :

| Name | Where the parser checks for it | Effect |
|---|---|---|
| `@noinline` | loop annotation slot | currently parsed but the codegen lowering for negative-inline-hint on loops is not yet wired ; today it has no observable effect |

## Unknown annotations

Both declaration and loop annotation slots accept a free `@Name`
or `@Name(args)`. Names the compiler doesn't understand are not a
hard error — they're carried through to the AST and silently
dropped. The intent is forwards-compatibility : adding `@cfg(...)`
or `@deprecated` later won't require rewriting every existing
source file.

If you're adding a new annotation as a compiler contributor, the
right places to wire it are :

- `axle_parser::declarations::annotations::parse_annotations`
  for the generic collector.
- `axle_sema::hir_builder::function::*` for declaration-level
  semantics.
- `axle_parser::statements::mod::parse_annotated_loop_statement`
  for loop-level (the loop path uses a tighter whitelist).

## See also

- [Language tour](./tour.md)
- [SIMD and auto-vectorisation](./simd.md)
- [FFI — calling C from Axle](./ffi.md)
