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

### Top-level constants

A `const` / `let` written at file scope is a **top-level constant**:

```axle
const SCREEN_W : i32 = 960;
const GRAVITY  : f64 = -9.81;
const TITLE          = "axle";   // type inferred → string
```

The initialiser must be a compile-time constant — a literal, optionally
negated (`-7`, `-9.81`). A missing or non-constant initialiser is **E0720
"must be initialised by a constant expression"**, and an initialiser whose
type contradicts the annotation is **E0001**. Sema evaluates the value and
codegen materialises it inline at each read (constants carry no runtime
storage). A top-level constant is visible to any module that imports it
(`use crate::config::SCREEN_W;`), so it is the idiomatic way to **export**
shared tunables across a project.

### Module-alias imports

A `use` whose whole path names a module file (rather than a symbol inside
one) binds that module as a **namespace alias**, so its members are then
written qualified — `module::name` — instead of importing each symbol on
its own line:

```axle
use crate::config;          // bind the `config` module

fn main() : i32 {
    return config::SCREEN_W; // qualified access, no per-symbol `use`
}
```

`use crate::config::SCREEN_W;` (symbol import, bare `SCREEN_W`) and
`use crate::config;` (module alias, `config::SCREEN_W`) are both valid; the
alias keeps a busy file's imports to a single line. `as` renames the alias
(`use crate::config as cfg;` → `cfg::SCREEN_W`). Several symbols from one
module collapse into braces — `use std::io::{FileInputStream,
FileOutputStream};` is shorthand for one `use` per name.

### Stdlib short module paths

Nested stdlib modules also answer to a flat short spelling. The on-disk
layout keeps thematic folders (`std/numeric/math`); the surface accepts
both the full path and the alias — they resolve to the same module
(`MODULE_PATH_ALIASES` in `axle_hir::stdlib_metadata`; mangling keys on
the module stem, so the alias never changes a symbol):

| Short spelling | Canonical module |
|---|---|
| `std::math` | `std/numeric/math` |
| `std::random` | `std/numeric/random` |
| `std::process` | `std/system/process` |
| `std::env` | `std/system/env` |
| `std::sysinfo` | `std/system/sysinfo` |
| `std::cli` | `std/system/cli` |
| `std::log` | `std/system/log` |
| `std::regex` | `std/text/regex` |
| `std::boxing` | `std/text/boxing` |
| `std::util` | `std/core/util` |
| `std::path` | `std/io/path` |

```axle
use std::math;               // same module as use std::numeric::math;

fn main() : i32 {
    let r : f64 = math::sqrt(2.0);
    return 0;
}
```

Non-async lambdas ship (see §Closures); an `async { … }` expression
*block* (unlike `async fn`, which is shipped) needs the same closure
capture as an `async` lambda, so both stay E0700/E0701-gated. See
[`../../roadmap/README.md`](../../roadmap/README.md).

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
