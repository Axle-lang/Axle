# `language/` — the surface the user writes

> Last review: 2026-11-29

| File | Object | Status |
|---|---|---|
| [`syntax-propositions-ouvertes.md`](syntax-propositions-ouvertes.md) | the 3 `PROP-XXX` that the consistency sweep leaves open: field separator, variant sub-patterns, `?.` on index | actionable description, no implementation. Ledger tracking `§15.5` |
| [`inline-llvm-block.md`](inline-llvm-block.md) | `llvm<T>(…) { … }`: an inline IR block, where the stdlib goes through libm / FFI | **viable, not executed** — nothing built is in the tree (no `llvm` token, no HIR node, no lowerer) |
| [`closures-capture-the-variable.md`](closures-capture-the-variable.md) | a lambda sees its function's variables: reading the current value, reassigning a `var`, the capture × lifetime matrix, the `Copy` / `Address` / `Cell` / `Transfer` modes | **principle decided 2026-11-24, cases to validate** — nothing is built |

The decisions register ([`../../decisions/`](../../decisions/README.md)) keeps what has been settled and is not reopened; these plans are what is still open.

Two other surface topics have their own folder: [`../types-and-contracts/`](../types-and-contracts/README.md) (bounded types, contracts) and [`../annotations/`](../annotations/README.md) (the annotation engine).
