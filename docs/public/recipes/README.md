---
title: "Recipes"
description: "Task-oriented Axle examples you can paste and run — each page focuses on one theme, from collections and I/O to OOP, strings and CLI tools."
tags: ["recipes", "examples", "how-to", "cookbook"]
---

# Recipes

Task-oriented examples. Each page takes one job — hold records, read a
file, parse text, build a CLI — and shows the idiomatic Axle for it,
with the reason each shape is the right one.

If you're new, read the [Language tour](../language/tour.md) and
[Conventions](../language/conventions.md) first — they cover the
shape of the language and the style every recipe assumes.

## Index

| Recipe | What you'll learn |
|---|---|
| [Collections](./collections.md) | `ArrayList`, `HashMap`, `HashSet`, fixed arrays, iteration patterns |
| [Object-oriented programming](./oop.md) | classes, inheritance, constructors, generics, `drop()` |
| [Traits in classes](./traits-in-classes.md) | contracts, default bodies, `impl` blocks, `when T is Bound` |
| [Runtime type tests](./runtime-type-tests.md) | `is`, `!is`, the `as` downcast |
| [Files and I/O](./io-files.md) | `Path`, `File`, `BufferedReader` / `BufferedWriter`, `Scanner`, in-memory streams |
| [Strings and text](./strings-text.md) | the `string` surface, `StringBuilder`, parsing, JSON, CSV, regex, encodings, hashes, UUIDs, semantic versions, escaping |
| [Numeric and time](./numeric-time.md) | primitive methods, `math::`, `Random`, `LocalDateTime`, durations |
| [CLI tools and system](./cli-system.md) | argv, env, standard paths, child processes, host info, logging |
| [Concurrency](./concurrency.md) | `spawn`, `async fn`, `await`, timers, deadlines, `Future::all`, channels, semaphores, threads |

Concurrency and error handling have their own chapters next to the
language features they exercise:

| Pattern | Chapter |
|---|---|
| `spawn` / `Future<T>` / `await` — the stackful task | [Concurrency → The task world](../concurrency/tasks.md) |
| `async fn` / `Future<T>` / `await` — the coroutine backing | [Concurrency → The async world](../concurrency/async.md) |
| `Future<T>` and `await`: one handle, one verb | [Futures and `await`](../concurrency/futures.md) |
| What a coroutine is, and when a task has no stack | [How a coroutine works](../concurrency/coroutines.md) |
| `Thread::run` / `Thread` / `.join()` — a platform thread | [Concurrency → The third backing](../concurrency/tasks-and-async.md#the-third-backing--thread) |
| locks, channels, atomics, `synchronized`, `Shared<T>` | [Concurrency → Concurrency primitives](../concurrency/concurrency-primitives.md) |
| `try` / `catch` / `throw`, `defer`, custom exceptions | [Errors → Error handling](../errors/error-handling.md) |

## How to read these

Every example is a self-contained snippet. Where it would compile
as a full program, it's shown as a `fn main() : i32`. Where it
illustrates a method or class fragment, just paste it into a
larger program.

Throws clauses are listed when they're non-obvious — the compiler
will tell you if you miss one.

Most examples don't show error handling for `IOException` /
`IndexOutOfBoundsException` etc.; in real code, propagate or
catch them per [error-handling.md](../errors/error-handling.md).

## See also

- [Language tour](../language/tour.md) — the syntax these
  recipes assume.
- [Conventions](../language/conventions.md) — naming, file
  layout, when to use which ownership mode.
- [Memory model](../memory/memory.md) — how `new T(...)` is
  routed to stack / arena / heap / shared.
- [`Shared<T>` reference counting](../memory/shared.md) —
  the refcount lifecycle behind the task-world recipes.
- [Standard library overview](../stdlib/overview.md) — the
  module map every recipe pulls from.
- [Concept index](../language/concept-index.md) — every concept on one
  page with a link to where it's documented.
