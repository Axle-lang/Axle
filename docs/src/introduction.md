# Introduction

**Axle** is a programming language with explicit memory tiers,
deterministic cleanup, and a modern compiler — without a GC and
with no lifetime annotations to write. Classes look familiar to
anyone who has written Kotlin or TypeScript; the compiler decides
under the hood whether each allocation lives on the stack, in
an arena, on the heap, or behind a refcount.

```axle
class Point {
    x : i64;
    y : i64;
    constructor(x : i64, y : i64) {
        self.x = x;
        self.y = y;
    }
    pub fn distance(self, other : Point) : i64 {
        let dx : i64 = self.x - other.x;
        let dy : i64 = self.y - other.y;
        return dx * dx + dy * dy;
    }
}

fn main() : i32 {
    let a : Point = new Point(0, 0);
    let b : Point = new Point(3, 4);
    println(a.distance(b));
    return 0;
}
```

`new Point(...)` looks heap-allocated to the programmer, but the
compiler proves it never outlives its declaring scope and gives
it a stack slot — zero `malloc`, zero `free`. The same compiler
rewrites `for (i of 0..n) { dst[i] = src[i]; }` into a `memcpy`,
vectorises hot loops, and frees `Shared<T>` handles
deterministically at refcount zero. You write ordinary code; the
compiler does the optimisations a hand-tuned C version would.

## Why Axle

- **A real type system, no ceremony.** `struct` value types, `enum`
  with exhaustive `match`, `trait` capability contracts, generics
  (`class Box<T>`, bounds, `match type T`), and `@derive(Eq, Ord,
  Hashable, ToString, Clone)` to drop the hand-written boilerplate —
  see [Generics and traits](./language/generics-and-traits.md).
- **No GC, no lifetime annotations.** The compiler checks ownership
  (move / use-after-free / borrow-escape) flow-sensitively — the
  guarantees a borrow checker gives you, with nothing to annotate.
  Every `new T(...)` lands in the right storage tier automatically. The compiler proves the
  cheapest safe home for each object across four tiers — **stack**
  (never escapes), **arena** (request-scoped, bulk-reset),
  **heap** (single owner), and **`Shared<T>`** (refcounted,
  cross-thread) — with no GC pauses and no lifetime annotations.
  See [Memory model](./memory/memory.md) for the rules you can
  rely on.
- **Error sets in the type.** A function's failure set is part of its
  return type — `: R ! E1, E2` ("returns `R`, or fails with `E`").
  A caller must handle every listed failure: declare it onward in its own
  `!` set — optionally marking each propagating call site with a postfix
  `?` so the fallible steps read at a glance — or catch it. No silent
  escapes, and no unchecked exemption. A value that may be absent is a nullable `T | null`; a value
  that may fail carries an error set `T ! E`. See
  [Error handling](./errors/error-handling.md).
- **First-class SIMD.** `a.fma(b, c)`, `v.sum()`,
  vector arithmetic `a + b`, with the same binary running
  AVX2+FMA on Haswell and the SSE2 fallback on Westmere. See
  [SIMD and auto-vectorisation](./vectorisation/simd.md).
- **Deterministic cleanup with `defer`.** No try-with-resources
  ceremony — `defer f.close();` runs on every exit path.
- **Two worlds of concurrency, one language.** Threads and
  coroutines are separate, deliberate surfaces. `spawn f(x)` runs
  `f` on its own OS thread and hands back a `Task<T>` you settle
  with `t.join()`; `async fn` / `await` run cooperative coroutines
  on an event loop and yield a `Future<T>`. The compiler keeps the
  two apart — `await` on a `Task` is rejected with a hint pointing
  you at `.join()` — so you always know whether a call costs a
  thread or a coroutine. See [Multithreading](./concurrency/multithreading.md).
- **Familiar stdlib.** `ArrayList<T>`, `HashMap<K,V>`, `println`,
  `IOException` — the names you already know, in the
  [Standard library](./stdlib/overview.md).

## Where to start

Pick the entry point that matches what you're doing right now:

| If you want to… | Go to |
|---|---|
| Install the compiler and run your first program | [Install](./getting-started/install.md) → [Hello, Axle](./getting-started/hello.md) |
| Split code into files, add dependencies, link a C library | [Projects and dependencies](./getting-started/projects.md) |
| Build the compiler from source | [Build the compiler](./getting-started/build.md) |
| Set up your editor (VS Code, or any LSP client) | [Editor support](./getting-started/editor.md) |
| See the surface syntax in one pass | [Language tour](./language/tour.md) |
| Understand when objects live on the stack vs heap | [Memory model](./memory/memory.md) |
| Share state across threads | [`Shared<T>`](./memory/shared.md) → [Multithreading](./concurrency/multithreading.md) |
| Write SIMD kernels | [SIMD and auto-vectorisation](./vectorisation/simd.md) |
| Call libc / OS APIs | [FFI](./interop/ffi.md) |
| Read every error code | [Reading compiler errors](./errors/errors.md) |
| Find a stdlib function | [Standard library overview](./stdlib/overview.md) → [API reference](./stdlib/reference/README.md) |
| Look up a task pattern | [Recipes](./recipes/README.md) |
| Understand what the compiler actually does | [Compiler internals](./internals/README.md) |

The [Concept index](./language/concept-index.md) cross-references every
keyword, type, annotation, and runtime guarantee to the page
that documents it.

## What this book covers

- **Getting started** — install the toolchain, build the
  compiler, run a sample program, wire up your editor.
- **Learning the language** — the surface syntax (language
  tour), generics and traits, the concept index, and idiomatic
  conventions.
- **Memory and ownership** — the four storage tiers, `Shared<T>`,
  and the escape / refcount analyses that pick and free them.
- **Vectorisation** — manual SIMD, `@vectorize` / `@unroll`, and
  the CPU dispatch that adapts one binary to the host.
- **Concurrency** — `spawn` / `await` and the synchronisation
  primitives (mutexes, atomics, channels).
- **Errors and exceptions** — reading diagnostics, the checked
  exception model, and how `throw` / `catch` dispatch underneath.
- **Interop (C / FFI)** — calling libc / OS APIs from Axle.
- **Recipes** — task-oriented patterns (collections, I/O,
  strings, OOP, CLI, …).
- **Compiler internals** — the loop / idiom rewrites and inlining
  decisions behind the scenes. Optional reading.
- **Standard library** — overview per module, plus an
  auto-generated API reference for every public class and
  function.

## Status

Axle is pre-1.0. The language design is stable enough to write
real programs but breaking changes still land.

## Reporting issues

Open an issue on the project's tracker. Include:

- the Axle source that reproduces the problem,
- the exact compiler version (`axle --version`),
- the host OS and LLVM version,
- the actual vs expected behaviour.

---

**Continue with** [Install the compiler](./getting-started/install.md) →
[Hello, Axle](./getting-started/hello.md) → [Language tour](./language/tour.md).
