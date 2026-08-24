# Parsed but not implemented

Surface the parser accepts and sema rejects with a specific code (E0700-E0708). Each entry is a reserved shape, not a bug — the diagnostic names the shape and the gap.

## Parsed but not implemented

Several constructs parse and type-check, then sema rejects them with a
spanned error because codegen has no lowering for them yet:

| Construct | Example | Error |
|---|---|---|
| `async (params) => body` lambda, `self`-referencing or nested-capturing lambda | — | E0700 |
| `async { … }` expression block | `let f = async { compute() };` | E0701 |
| Try-with-resources | `try (let f = open(p)) { … }` | E0703 |
| Nested type declaration (`class` / `struct` in a fn body) | — | E0705 |

Non-async lambdas ship (see §Closures); an `async { … }` expression
*block* (unlike `async fn`, which is shipped) needs the same closure
capture as an `async` lambda, so both stay E0700/E0701-gated. See
[`../../roadmap/README.md`](../../roadmap/README.md).

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations, including top-level constants
- [`modules-and-imports.md`](modules-and-imports.md) — `use`, module aliases, short stdlib paths
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
