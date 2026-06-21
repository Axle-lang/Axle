---
title: "Recipes"
description: "Task-oriented Axle examples you can paste and run — each page focuses on one theme, from collections and I/O to OOP, strings and CLI tools."
tags: ["recipes", "examples", "how-to", "cookbook"]
---

# Recipes

Task-oriented examples. Each page focuses on one theme and shows
patterns you can paste into a `.axle` file and run.

If you're new, read the [Language tour](../language/tour.md) and
[Conventions](../language/conventions.md) first — they cover the
shape of the language and the style every recipe assumes.

## Index

| Recipe | What you'll learn |
|---|---|
| [Collections](./collections.md) | `ArrayList`, `HashMap`, `HashSet`, iteration patterns |
| [Object-oriented programming](./oop.md) | classes, inheritance, interfaces, generics |
| [Files and I/O](./io-files.md) | `File`, `BufferedReader` / `Writer`, streams |
| [Strings and text](./strings-text.md) | string ops, `StringBuilder`, parsing, regex, JSON |
| [Numeric and time](./numeric-time.md) | `Math`, `Random`, `LocalDateTime`, timestamps |
| [CLI tools and system](./cli-system.md) | argv, env, paths, child processes, logging |

The concurrency and error-handling patterns have their own
chapters next to the language features they exercise :

| Pattern | Chapter |
|---|---|
| `spawn` / `await` / `Shared<T>` / `synchronized` | [Concurrency → Multithreading](../concurrency/multithreading.md) |
| atomics, locks, channels, latches, semaphores | [Concurrency → Concurrency primitives](../concurrency/concurrency-primitives.md) |
| `try` / `catch` / `throw`, `defer`, custom exceptions | [Errors → Error handling](../errors/error-handling.md) |

## How to read these

Every example is a self-contained snippet. Where it would compile
as a full program, it's shown as a `fn main() : i32`. Where it
illustrates a method or class fragment, just paste it into a
larger program.

Throws clauses are listed when they're non-obvious — the compiler
will tell you if you miss one.

Most examples don't show error handling for `IOException` /
`IndexOutOfBoundsException` etc. ; in real code, propagate or
catch them per [error-handling.md](../errors/error-handling.md).

## See also

- [Language tour](../language/tour.md) — the syntax these
  recipes assume.
- [Conventions](../language/conventions.md) — naming, file
  layout, when to use which ownership mode.
- [Memory model](../memory/memory.md) — how `new T(...)` is
  routed to stack / arena / heap / shared.
- [`Shared<T>` reference counting](../memory/shared.md) —
  the refcount lifecycle behind the multithreading recipes.
- [Standard library overview](../stdlib/overview.md) — the
  module map every recipe pulls from.
- [Concept index](../language/concept-index.md) — every concept on one
  page with a link to where it's documented.
