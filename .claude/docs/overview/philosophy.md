# Philosophy

Axle aims at both ends of the usual tradeoff:
- the **write-ability** of high-level languages (Kotlin, TypeScript, Java)
- the **performance and control** of low-level languages (C++, Rust)

Without paying either the price of a GC, or the cognitive load of a user-facing borrow checker.

## Principles

### No garbage collector
Axle rejects GC. Stop-the-world pauses are incompatible with the p99 tail-latencies of a server under load. Instead: static compile-time analysis + deterministic cleanup via RAII / `defer` / destructors.

### No user-facing borrow checker
Rust-style borrow checkers are correct but costly to learn. Axle uses two simple **ownership prefix keywords** on params (`own`, `mut`, default = borrow) plus the `Shared<T>` type wrapper for refcounted pointers. Covers the common patterns without lifetime annotations.

### Everything proved in sema
All semantic decisions (typing, ownership, escape, effects, inlining, const-folding) happen during **semantic analysis** on the HIR. The LLVM codegen is a transcriber: it reads the enriched HIR and emits the corresponding IR. No semantic logic at the backend.

Consequence: Axle can beat clang `-O0` because we arrive at the backend with already-optimised IR.

### Four memory tiers
- **Stack** — when sema proves an object doesn't leave its scope
- **Arena** — for request-scoped structures (O(1) allocation, O(chunks) reset)
- **Heap (owned)** — unique ownership, deterministic free
- **Heap (shared)** — atomic refcount for cross-thread sharing

The compiler picks; the user writes `let x = new Foo()` and that's it. Detail in [`../memory/`](../memory/).

### LLVM backend
We compile to LLVM 18 via `inkwell`, then link via `lld`. We attach metadata massively (`!tbaa`, `!range`, `!invariant.load`, `nonnull`, fast-math, branch_weights, …) so LLVM sees at least as much information as in code produced by clang — often more, thanks to the static ownership guarantees we have and C++ doesn't.

## See also

- [`pipeline.md`](pipeline.md) — how the AST becomes a binary
- [`crate-layout.md`](crate-layout.md) — the 14 crates and their roles
- [`../memory/philosophy.md`](../memory/philosophy.md) — why no GC / no borrow checker in detail
