---
title: "Reading compiler errors"
description: "The five rules behind Axle's compiler diagnostics — no jargon, always a hint, always the source — that make error messages easy to scan and fix."
tags: ["errors", "diagnostics", "compiler", "troubleshooting"]
---

# Reading compiler errors

Axle's compiler is built around five rules for error messages.
Knowing them up front makes the messages much easier to scan.

## The five rules

1. **No jargon.** "type mismatch" is rendered as "the variable
   expects `i32`, but you gave it a `string`".
2. **Every error carries a hint.** The next line tells you the
   concrete fix.
3. **Always with source context.** A snippet of your code with
   coloured arrows pointing at the relevant span.
4. **One root cause = one message.** The compiler suppresses
   cascading downstream errors so you only fix one thing at a
   time.
5. **Plain prose.** Not "expected expression, got SemicolonToken"
   but "missing value before the `;`".

## Anatomy

```
error[E0001]: the variable `x` is declared `i32`, but the
              expression is `string`
  ┌─ hello.axle:3:9
  │
3 │ let x : i32 = "ten";
  │     ─       ^^^^^^ this is a string literal
  │     └ declared as i32 here
  │
  hint: parse the literal with `I32::parse("ten")` (it
        throws `ParseException`) or change the declared type to
        `string`
```

- `error[E####]` — severity + stable error code.
- `┌─ file:line:col` — the primary span.
- The bottom block of arrows shows **two related spans**
  (declaration vs. expression) so you don't have to scroll.
- `hint:` is always actionable. Copy-paste-ready when possible.

## Severity

| Severity   | Effect                                                  |
|------------|---------------------------------------------------------|
| `error`    | Blocks compilation. The binary won't be produced.       |
| `warning`  | Compilation proceeds; flagged at the end of the report. |
| `note`     | Pure information attached to a primary diagnostic.      |

Today the compiler emits only `error`; the `warning` and `note`
channels are defined but reserved for future passes.

## Multiple errors

The compiler **never bails on the first error**. The pipeline
runs to completion at each phase, collects every error it finds,
and prints them together. If you fix the first one and the rest
disappear, that's the cascade suppression working — the first
was the true root cause.

## Code ranges

The catalogue is organised by concern, not by phase:

| Range          | Concern                                                                           |
|----------------|-----------------------------------------------------------------------------------|
| `E0001`–`E0021` | Typing, shape, naming, arity, unreachable code, and literal division by zero (`E0019`) |
| `E0281`         | Ownership declaration — a `mut` parameter declared but never mutated. (`own` consumed twice is caught by the branch-aware flow lattice, `E0501`; `E0282` is a reserved slot, never emitted.) |
| `E0293`–`E0294` | Bounds analysis (compile-time index out of bounds, negative index)                |
| `E0501`–`E0508` | Ownership flow lattice (use-after-move, double-move, move-out-of-borrow, refcount imbalance, …) |
| `E0509`–`E0510` | Concurrency (`spawn` capturing a local borrow, double `await`)                    |
| `E0511`         | Closeable local went out of scope without a visible `close()`                     |
| `E0513`         | A `borrowed` / `mut` reference escapes its owner — returned from the function, or stored into a field, an array element, or through a pointer (only `own` / `Shared<T>` may outlive the call) |
| `E0517`         | `for … of` iterable that isn't a `Range<T>`                                       |
| `E0520`–`E0522` | *(reserved, not emitted)* `Shared::wrap` / `Shared::try_unwrap` transitions — today surfaced through `E0006` and the `E0501`–`E0505` flow lattice |
| `E0526`         | *(reserved, not emitted)* dynamic-array alias origin — handled conservatively by the cleanup pass, not rejected |
| `E0700`–`E0705` | Unimplemented language features (lambda, `async { }` expression, try-with-resources, nested type declarations). `E0702` and `E0704` are unused slots in this range, never emitted |
| `E0707`         | Raw-pointer operation outside `unsafe` — a `ptr<T>` dereference or an `i64 ↔ ptr<T>` cast must sit inside an `unsafe { … }` block |
| `E0710`–`E0713` | `spawn` dispatch — ABI mismatch, stdlib handle method, handle constructor, non-supported call shape |
| `E0714`–`E0718` | SIMD vector method dispatch — unknown method (or the static spelling of an instance op), wrong arity, wrong arg type, literal lane mismatch, wrong-lane-family op (`fma` on integer lanes / `movemask` on float lanes) |
| `E0727`         | SIMD `movemask` on a shape with more than 32 lanes — the per-lane bit mask can't fit an `i32` |
| `E0719`         | Wrong concurrency verb — `await` on a `Task<T>` (threads are joined) or `.join()` on a `Future<T>` (async machines are awaited) |
| `E0720`         | Top-level `const` / `let` with a missing or non-constant initialiser (the initialiser must be a literal, optionally negated) |
| `E0721`–`E0726` | Async structural gates — `await` in a loop / in `defer`-`try`-`synchronized`, `async fn main`, `spawn` of an async fn, arena use, async fn without any suspension point |
| `W01xx`         | *(reserved)* warning channel — no warnings are emitted today                      |

The full per-code catalogue is maintained alongside the compiler
source in the repository's contributor-side documentation. It is
the source of truth and always matches what the running compiler
emits.

## When the message isn't enough

If a message points at the wrong span, or the hint isn't
actionable, that's a bug — report it on the project tracker
with the source snippet, the exact compiler version
(`axle --version`), and what you expected. The error UX is
considered a feature, not an afterthought.

## See also

- [Language tour](../language/tour.md) — the surface syntax most
  diagnostics point at.
- [Memory model](../memory/memory.md) — ownership rules behind the
  E0501–E0508 family.
- [`Shared<T>` reference counting](../memory/shared.md) — the lifecycle
  rules that produce refcount-imbalance diagnostics.
- [SIMD and auto-vectorisation](../vectorisation/simd.md) — the E0714–E0718
  vector-method dispatch errors in context.
- [Error handling](./error-handling.md) — patterns Axle
  programmers actually write.
- [Exception dispatch](./exception-dispatch.md) — how `throw` /
  `catch` resolve underneath the checked-exception model.
- [Concept index](../language/concept-index.md) — every error-code range
  cross-linked to where it's documented.
