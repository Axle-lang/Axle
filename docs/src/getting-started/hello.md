---
title: "Hello, Axle"
description: "Write, compile and run your first Axle program: the classic hello world, the main signature, and how to build and execute a .axle file."
tags: ["getting-started", "tutorial", "hello-world"]
---

# Hello, Axle

```axle
// hello.axle
fn main() : i32 {
    Console::println("Hello, Axle!");
    return 0;
}
```

```bash
./target/release/axle build hello.axle -o hello
./hello
# Hello, Axle!
```

## Inspect what the compiler produced

```bash
# LLVM IR (post-optimiser when `-O > 0`)
./target/release/axle build hello.axle -O 2 --emit llvm -o hello.ll

# Native assembly
./target/release/axle build hello.axle -O 2 --emit asm -o hello.s

# Intermediate-representation debug dumps (provisional shape)
./target/release/axle build hello.axle --emit hir -o hello.hir
./target/release/axle build hello.axle --emit ast -o hello.ast
```

## A slightly bigger example

```axle
use std::collections::ArrayList;

fn main() : i32 {
    let xs : ArrayList<i64> = new ArrayList<i64>();
    let i : i64 = 0;
    while (i < 10) {
        xs.add(i * i);
        i = i + 1;
    }
    let sum : i64 = 0;
    let j : i32 = 0;
    while (j < xs.size()) {
        sum = sum + (xs.get(j) ?? 0);   // in range — never null
        j = j + 1;
    }
    Console::println(sum);      // 285
    return 0;
}
```

`Console::println` is overloaded over `string` / `i32` / `i64` /
`f64` / `bool`; the compiler picks the matching overload
at the call site, no per-type variant name.

`ArrayList` lives in `std::collections` — see the
[API reference](../stdlib/reference/collections.md) for the
complete method list.

## See also

- [Language tour](../language/tour.md) — the surface syntax in
  one pass.
- [Memory model](../memory/memory.md) — what `new T(...)`
  actually does.
- [Recipes](../recipes/README.md) — task-oriented examples
  (collections, I/O, multithreading, …).
- [Concept index](../language/concept-index.md) — every concept on one
  page with a link to where it's documented.
