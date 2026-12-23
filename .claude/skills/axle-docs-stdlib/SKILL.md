---
name: axle-docs-stdlib
description: "The Axle standard library — the `std/*` module surface (collections, io, net, text, numeric, time, sys, concurrent, core, lang), the surface convention that decides whether a name is a method or a free function, and when a module needs a Rust native at all. Load when adding or changing a stdlib module, answering \"what does `std::x` expose\", or deciding where a new public name belongs."
---

# Axle — standard library (`std/*`)

The `.axle` modules under `crates/5-stdlib/axle_stdlib/axle/`, plus Rust shims
under `native/` for the modules the **language cannot express** — not for
"the ones that touch the OS".

## Read first

- @docs/internal/stdlib/README.md — module count and layout, how a module path mirrors the on-disk file, and the narrow rule for when a Rust native is warranted.
- @docs/internal/stdlib/surface-convention.md — the one rule that places every public name: who is the subject? (method vs free function vs static).

## Modules

- @docs/internal/stdlib/collections.md — `ArrayList` / `HashMap` / `HashSet` and the full monomorphisation of generic containers.
- @docs/internal/stdlib/text.md — the builtin `string` methods and properties, plus the `std/text` sub-modules.
- @docs/internal/stdlib/io.md — `std/io` + `std/io/path`: the class-based byte-stream and file API, and why it is streaming-only.
- @docs/internal/stdlib/net.md — `std/net` + `std/net/dns`, including the readiness-driven `…Async` verbs.
- @docs/internal/stdlib/numeric.md — `std/numeric/*`: IEEE-754 scalar numerics, and what throws and what does not.
- @docs/internal/stdlib/time.md — `std/time` + `std/time/datetime`: saturating `i64` millisecond arithmetic, pure Axle.
- @docs/internal/stdlib/sys.md — `std/sys` + sub-modules, including the logger that keeps its `std/system/log` path.
- @docs/internal/stdlib/concurrent.md — `std/concurrent`: the task and thread surface as the stdlib exposes it.
- @docs/internal/stdlib/core.md — `std/core/*`: byte-level primitives shared by the pure-Axle stdlib.
- @docs/internal/stdlib/lang.md — `std/lang`: the exception subclass cascade (catchable types with no members).

## Related

- @docs/internal/language/modules-and-imports.md — how a `use` path is checked and how a crate re-exports.
- @docs/internal/sema/lowering/stdlib-generic-monomorphisation.md — how a generic stdlib class is instantiated in user code.
- @docs/internal/sema/lowering/stdlib-class-synthesis.md — how a stdlib class is synthesised when referenced without `use`.
- @docs/internal/runtime/README.md — the `.axle` modules loaded *before* any `std/*`, and the Rust crate behind them.
