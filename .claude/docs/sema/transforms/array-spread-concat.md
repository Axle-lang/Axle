# Array spread & concatenation — enriched array literals + `ArrayConcat`

> **Status**: SHIPPED (feature `feat/async-all`, Phase A).
> **Owner contract honoured**: "sema decides, codegen transcribes" — every
> shape decision (dynamic vs fixed, element copy-ownership, alloc tier) is a
> field stamped on the HIR by an `axle_sema` pass; `axle_codegen` only reads it.

This is **Phase A** of the array/async work. It is a self-contained language
feature (spread elements, array concatenation, runtime-sized array literals)
that is testable on its own. **Phase B** (`await all` / `Async::all`) is built
on top of it — see
[`../../concurrency/join-all.md`](../../concurrency/join-all.md).

---

## Pages

| Page | Covers |
|---|---|
| [`array-spread-concat/semantics.md`](array-spread-concat/semantics.md) | overview; goals and non-goals; grammar; evaluation order; interaction with ownership and exceptions |
| [`array-spread-concat/ownership.md`](array-spread-concat/ownership.md) | element copy-ownership contract; `Shared<U>` co-ownership; rejection of owned non-shared elements |
| [`array-spread-concat/lowering.md`](array-spread-concat/lowering.md) | pipeline trace; AST/HIR forms; sema lowering routes; analyses; drop insertion; codegen; diagnostics; test samples; task breakdown; risks & alternatives |

---

## See also

- [`../../concurrency/join-all.md`](../../concurrency/join-all.md) — Phase B,
  which materialises its `Future<T>[]` buffer through `ArrayConcat`.
- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)
  — the dynamic-array header, free path, and element-cleanup matrix reused here.
- [`../analyses/lowering-stamps.md`](../analyses/lowering-stamps.md) — the
  stamped-field discipline `copy_inc` / `strategy` follow.
