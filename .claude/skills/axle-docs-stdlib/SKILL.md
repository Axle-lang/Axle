---
name: axle-docs-stdlib
description: "The Axle standard library — the `std/*` module surface (collections, io, net, text, numeric, time, sys, concurrent, core, lang), the surface convention that decides whether a name is a method or a free function, and when a module needs a Rust native at all. Load when adding or changing a stdlib module, answering \"what does `std::x` expose\", or deciding where a new public name belongs."
---

# Axle — standard library (`std/*`)

The `.axle` modules under `crates/5-stdlib/axle_stdlib/axle/`, plus Rust shims
under `native/` for the modules the **language cannot express** — not for
"the ones that touch the OS".

## Read first

- @.claude/docs/stdlib/README.md — module count and layout, how a module path mirrors the on-disk file, and the narrow rule for when a Rust native is warranted.
- @.claude/docs/stdlib/surface-convention.md — the one rule that places every public name: who is the subject? (method vs free function vs static).

## Modules

- @.claude/docs/stdlib/collections.md — `ArrayList` / `HashMap` / `HashSet` and the full monomorphisation of generic containers.
- @.claude/docs/stdlib/text.md — the builtin `string` methods and properties, plus the `std/text` sub-modules.
- @.claude/docs/stdlib/io.md — `std/io` + `std/io/path`: the class-based byte-stream and file API, and why it is streaming-only.
- @.claude/docs/stdlib/net.md — `std/net` + `std/net/dns`, including the readiness-driven async verbs.
- @.claude/docs/stdlib/numeric.md — `std/numeric/*`: IEEE-754 scalar numerics, and what throws and what does not.
- @.claude/docs/stdlib/time.md — `std/time` + `std/time/datetime`: saturating `i64` millisecond arithmetic, pure Axle.
- @.claude/docs/stdlib/sys.md — `std/sys` + sub-modules, including the logger that keeps its `std/system/log` path.
- @.claude/docs/stdlib/concurrent.md — `std/concurrent`: the async/thread surface as the stdlib exposes it.
- @.claude/docs/stdlib/core.md — `std/core/*`: byte-level primitives shared by the pure-Axle stdlib.
- @.claude/docs/stdlib/lang.md — `std/lang`: the exception subclass cascade (catchable types with no members).

## Related

- @.claude/docs/language/modules-and-imports.md — how a `use` path is checked and how a crate re-exports.
- @.claude/docs/sema/lowering/stdlib-generic-monomorphisation.md — how a generic stdlib class is instantiated in user code.
- @.claude/docs/sema/lowering/stdlib-class-synthesis.md — how a stdlib class is synthesised when referenced without `use`.
- @.claude/docs/runtime/README.md — the `.axle` modules loaded *before* any `std/*`, and the Rust crate behind them.
