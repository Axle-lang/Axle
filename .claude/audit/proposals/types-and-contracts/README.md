# `types-and-contracts/` — saying what a value can be, and proving it

> Last review: 2026-11-29

| File | Object | Status |
|---|---|---|
| [`range-types-and-multidimensional-iteration.md`](range-types-and-multidimensional-iteration.md) | bounds in the primitive types, numeric and relational interprocedural analysis, stepped and multidimensional `for`, `Vector` / `Matrix` / `Tensor` | **phase 1 landed in 0.24.0** (bounded integers `i32<0..28>`, CHANGELOG 0.24.0); the rest is **proposal**, it overlaps the existing bounds and relational analyses. Three surface decisions still to take (bounds against generics, multidimensional `for`, const generics). Ledger tracking `§485` |
| [`refinement-contracts.md`](refinement-contracts.md) | refinement contracts `@requires` / `@ensures` / `@effect` / `@non_null_when` | **viable, not executed** — no contract surface exists; the *inference* half of the same machinery exists (`axle_sema_kernel::relational`, the domains) |

Both plans start from the same observation: the relational analysis **infers** facts (`i < n ≤ size`) that the user can neither **declare** nor **require**. The first proposes putting them into the types, the second into function contracts. Choosing between the two surfaces is a language decision, to be taken before executing either one.

## What links them to `resource-audit/`

A contract `@requires(n <= 1000)` is exactly a permanent `assume`: it bounds a symbol that the cost analysis cannot bound (`UnboundedInput`). If one of these plans is executed, the resource analysis no longer needs an `assume` for the functions that carry it ([`../resource-audit/03-analyse-statique.md`](../resource-audit/03-analyse-statique.md)).
