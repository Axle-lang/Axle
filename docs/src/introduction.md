# Introduction

**Axle** is a programming language with explicit memory tiers,
deterministic cleanup, and a Rust-style compiler architecture —
without a GC and without a user-facing borrow checker. Classes
look familiar to anyone who has written Java or Kotlin; the
compiler decides under the hood whether each allocation lives on
the stack, in an arena, on the heap, or behind a refcount.

```axle
class Point {
    x : i64,
    y : i64,
    constructor(x : i64, y : i64) {
        this.x = x;
        this.y = y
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
    Console.printlnI64(a.distance(b));
    return 0;
}
```

`new Point(...)` looks heap-allocated to the programmer but the
compiler's escape analysis promotes it to the stack when it
doesn't outlive its declaring scope — zero `malloc`, zero
`free`.

## What this book covers

- **Getting started** — install the toolchain, build the
  compiler, run a sample program.
- **The Axle language** — a quick tour of the surface syntax.
- **Standard library** — overview per module, plus an
  auto-generated API reference for every public class and
  function.

## Who this is for

- **Beta testers / early users** — start with *Getting started*,
  read the *Language tour*, then dip into the *Standard library*
  reference whenever you need a specific function.
- **Compiler contributors** — the compiler's internal specs live
  separately under `.claude/docs/` in the repo and are not
  surfaced in this book. They cover sema passes, codegen lowering
  patterns, runtime ABI, and so on; ask in the project chat if
  you want a pointer into them.

## Status

Axle is pre-1.0. The language design is stable enough to write
real programs (see the `tests/bench/` programs in the repo) but
breaking changes still land.

## Reporting issues

Open an issue on the project's GitLab tracker. Include:

- the Axle source that reproduces the problem,
- the exact compiler version (`axle --version`),
- the host OS and LLVM version,
- the actual vs expected behaviour.
