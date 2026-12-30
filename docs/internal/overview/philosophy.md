# Philosophy

**What it is.** The design stance behind every choice in Axle. **Why it matters.** Each later page applies one of these principles; knowing them tells you which side of a trade-off a decision took. **How to use it.** Read it before proposing a feature that adds a runtime cost or a user-facing ownership rule.

Axle aims at both ends of the usual tradeoff:
- the **write-ability** of a high-level language
- the **performance and control** of a low-level one

Without paying either the price of a GC, or the cognitive load of a user-facing borrow checker.

## Principles

### No garbage collector
Axle rejects GC. Stop-the-world pauses are incompatible with the p99 tail-latencies of a server under load. Instead: static compile-time analysis + deterministic cleanup via RAII / `defer` / destructors.

### No user-facing borrow checker
Ownership rules that the author has to prove are costly to learn. Axle uses two simple **ownership prefix keywords** on params (`own`, `mut`, default = borrow) plus the `Shared<T>` type wrapper for refcounted pointers. Covers the common patterns without lifetime annotations.

### Everything proved in sema
All semantic decisions (typing, ownership, escape, effects, inlining, const-folding) happen during **semantic analysis** on the HIR. The LLVM codegen is a transcriber: it reads the enriched HIR and emits the corresponding IR. No semantic logic at the backend.

Consequence: LLVM receives IR that sema has already simplified and annotated, so the backend has no semantic decisions left to make.

### Four memory tiers

| Tier | When it is used |
|---|---|
| Stack | When sema proves an object doesn't leave its scope |
| Arena | Request-scoped structures (O(1) allocation, O(chunks) reset) |
| Heap (owned) | Unique ownership, deterministic free |
| Heap (shared) | Atomic refcount for cross-thread sharing |

Large constant-size arrays take the huge-page allocator, a sub-tier of
Heap (owned).

The compiler picks; the user writes `let x = new Foo()` and that's it.

```text
  new Foo()  ──▶ sema proves where it lives ──▶ Stack │ Arena │ Heap (owned) │ Heap (shared)
```

Detail in [`../memory/`](../memory/).

### LLVM backend

We compile to LLVM 21 via `inkwell`, then link via `lld`.

Codegen attaches LLVM metadata (`!tbaa`, `!range`, `!invariant.load`, `nonnull`, fast-math, branch weights, …) so that LLVM sees the facts sema proved. The static ownership guarantees are the extra source of such facts.

## Limits / Uncabled

A principle is a stance, not a check. Where a principle is held mechanically,
the table names what holds it; the rest is held by review.

| Principle | Held by | State |
|---|---|---|
| Everything proved in sema | CONV-001 and `axle_internal_lint` rules `hir-walker-in-codegen` and `hir-visit-in-codegen` | Mechanical for codegen reads of HIR shape |
| Four memory tiers | The exhaustive `Tier` enum in `axle_hir_core` | Mechanical at each tier-deciding site |
| No garbage collector | None | A design choice; no gate can see a GC that is absent |
| No user-facing borrow checker | The flow lattice (E0501 to E0506) and the borrow-escape check (E0513) in sema | Mechanical for what the lattice covers; there is no lifetime syntax to gate |


## See also

- [`pipeline.md`](pipeline.md) — how the AST becomes a binary
- [`crate-layout.md`](crate-layout.md) — the 39 crates and their roles
- [`../memory/philosophy.md`](../memory/philosophy.md) — why no GC / no borrow checker in detail
