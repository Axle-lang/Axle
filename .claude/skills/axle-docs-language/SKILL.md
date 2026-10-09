---
name: axle-docs-language
description: "The Axle *user-facing* language surface — what a programmer writes: declarations and visibility, types, classes vs structs, traits / `match type` / `@derive`, enums and `match`, operators and control flow, exceptions and `!` effect sets, modules and `use`, concurrency (`spawn`, `async fn`, `Thread`) and closures syntax, `Closeable` resources and annotations, C interop (`extern` blocks, `@target`, callbacks) / `axle.toml` crates, and what parses but is not implemented. Load when writing or reviewing `.axle` code, `tests/samples/`, `docs/` user pages, or a new stdlib surface."
---

# Axle — the language, as users see it

The shipped surface: syntax and observable semantics. Compiler internals are the
`axle-docs-sema` / `axle-docs-codegen` skills; the *target* (unshipped) surface is
`.claude/docs/north-star.md`.

## Read first

- @.claude/docs/language.md — the index over `language/`, one page per area, in reading order.

## One page per area

- @.claude/docs/language/declarations.md — item order in a file, the visibility ladder, when `;` is required, and how `let` / `const` / `fn` are written.
- @.claude/docs/language/types.md — every type the surface offers, how each is spelled, and which are value vs reference types.
- @.claude/docs/language/classes-and-structs.md — `class` (reference, inheritance, methods) vs `struct` (value type): what each may declare, and how construction and dispatch differ.
- @.claude/docs/language/traits-and-generics.md — the `trait` capability contract, `match type`, and the `@derive` annotation that generates boilerplate.
- @.claude/docs/language/enums-and-matching.md — payload-bearing enums as inline tagged unions, the `match` forms that destructure them, exhaustiveness and guards.
- @.claude/docs/language/expressions-and-control-flow.md — the operator table with precedence and short-circuit rules, plus `if` / `while` / `for` / `defer` / `synchronized`.
- @.claude/docs/language/exceptions.md — failure in the return type: declaring an error set, how a throw propagates, what `catch` / `finally` do.
- @.claude/docs/language/modules-and-imports.md — what a `use` line names, how a path is checked against the library it points into, and re-exports.
- @.claude/docs/language/concurrency-and-closures.md — the two concurrency backings (`spawn` → `Future<T>`, an `async fn` call → `Future<T>`), what an `async fn` body refuses (E0721–E0726, E0767), the `Thread` class and its `.join()`, and the lambda surface whose capture rules tie them together.
- @.claude/docs/language/resources-and-annotations.md — `Closeable` and the release contract E0511 enforces, plus `@upsert` (which container methods probe / read a slot / write one).
- @.claude/docs/language/interop-and-crates.md — `extern "C"` / `@link(symbol = …)` / `ptr<T>` / `unsafe` at the C boundary, `extern … from` blocks and the `@target` they admit, C callbacks, and how `axle.toml` packages a crate and resolves dependencies.
- @.claude/docs/language/unimplemented.md — surface the parser accepts and sema rejects with a specific code (E0700–E0709): reserved shapes, not bugs.

## Related

- @.claude/docs/north-star.md — the coherent target surface and what is design-only.
- @.claude/docs/stdlib/surface-convention.md — who is the subject of a stdlib name (the rule that places every public stdlib symbol).
