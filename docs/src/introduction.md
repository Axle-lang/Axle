# Introduction

**Axle** is a programming language with explicit memory tiers,
deterministic cleanup, and a modern compiler — without a GC and
without a user-facing borrow checker. Classes look familiar to
anyone who has written Java or Kotlin; the compiler decides
under the hood whether each allocation lives on the stack, in
an arena, on the heap, or behind a refcount.

```axle
class Point {
    x : i64,
    y : i64,
    constructor(x : i64, y : i64) {
        this.x = x;
        this.y = y;
    }
    fn distance(other : Point) : i64 {
        let dx : i64 = this.x - other.x;
        let dy : i64 = this.y - other.y;
        return dx * dx + dy * dy;
    }
}

fn main() : i32 {
    let a : Point = new Point(0, 0);
    let b : Point = new Point(3, 4);
    Console.println(a.distance(b));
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

- **No GC, no borrow checker.** Every `new T(...)` lands in the
  right storage tier automatically — see
  [Memory model](./language/memory.md) for the rules you can
  rely on.
- **Checked exceptions, like Java.** A function's `throws` set
  is part of its type. Callers either propagate or catch every
  declared exception — no silent escapes. The format is in
  [Reading compiler errors](./language/errors.md).
- **First-class SIMD.** `f32x8.fma(a, b, c)`, `f32x8.sum(v)`,
  vector arithmetic `a + b`, with the same binary running
  AVX2+FMA on Haswell and the SSE2 fallback on Westmere. See
  [SIMD and auto-vectorisation](./language/simd.md).
- **Deterministic cleanup with `defer`.** No try-with-resources
  ceremony — `defer f.close();` runs on every exit path.
- **Java-style stdlib.** `ArrayList<T>`, `HashMap<K,V>`,
  `Console.println`, `IOException` — the names you already
  know, in the [Standard library](./stdlib/overview.md).

## Where to start

Pick the entry point that matches what you're doing right now:

| If you want to… | Go to |
|---|---|
| Install the compiler and run your first program | [Install](./install.md) → [Hello, Axle](./hello.md) |
| Build the compiler from source | [Build the compiler](./build.md) |
| Set up your editor (VS Code, or any LSP client) | [Editor support](./editor.md) |
| See the surface syntax in one pass | [Language tour](./language/tour.md) |
| Understand when objects live on the stack vs heap | [Memory model](./language/memory.md) |
| Share state across threads | [`Shared<T>`](./language/shared.md) → [Multithreading](./recipes/multithreading.md) |
| Write SIMD kernels | [SIMD and auto-vectorisation](./language/simd.md) |
| Call libc / OS APIs | [FFI](./language/ffi.md) |
| Read every error code | [Reading compiler errors](./language/errors.md) |
| Find a stdlib function | [Standard library overview](./stdlib/overview.md) → [API reference](./stdlib/reference/README.md) |
| Look up a task pattern | [Recipes](./recipes/README.md) |
| Understand what the compiler actually does | [Under the hood](./internals/README.md) |

The [Concept index](./concept-index.md) cross-references every
keyword, type, annotation, and runtime guarantee to the page
that documents it.

## What this book covers

- **Getting started** — install the toolchain, build the
  compiler, run a sample program, wire up your editor.
- **The Axle language** — surface syntax, memory model,
  `Shared<T>`, SIMD, FFI, annotations, error format.
- **Recipes** — task-oriented patterns (concurrency,
  collections, I/O, strings, OOP, CLI, error handling, …).
- **Under the hood** — the analyses and rewrites the compiler
  runs behind the scenes. Optional reading; explains *why* a
  given allocation went where it did.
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

**Continue with** [Install the compiler](./install.md) →
[Hello, Axle](./hello.md) → [Language tour](./language/tour.md).
