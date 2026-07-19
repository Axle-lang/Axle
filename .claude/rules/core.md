# Core Rules — pointer

> The coding constitution for this repository is **[`CONVENTIONS.md`](CONVENTIONS.md)**
> (`CONV-001 … CONV-036`). Read it first — it is the single source of
> truth for how to write code here, with the compiler-specific context
> (the "sema decides, codegen reads" contract, the SSOT rules, the
> enforcement mapping to `tools/check_*.sh`).

This file holds only the handful of generic Rust rules that are not
already covered, case by case, in `CONVENTIONS.md`. Everything style-,
structure-, error-, or comment-related lives there.

---

## Generic Rust rules (not duplicated in CONVENTIONS.md)

### G-1 — Clone with a reason
Clone only when the value must outlive its source, needs an independent
mutation, or must cross a thread boundary. A `.clone()` used to dodge the
borrow checker is a design smell — understand the lifetime instead.
A reference is the default; `clone()` is the exception you can justify.

### G-2 — Explicit lifetimes when several are in play
Lifetime elision is fine for the single-input case. When two references
of different provenance flow through a function or struct, annotate the
lifetimes so the relationship is documented, not inferred by the reader.

### G-3 — Immutable by default
`let`, not `let mut`, unless a mutation is genuinely needed. A `mut`
binding signals "this changes"; using it where it doesn't applies an
unwarranted warning to the reader.

### G-4 — Iterators over imperative loops
Prefer `.iter().filter().map().collect()` to a `for` loop that pushes
into a fresh `mut Vec`, when it reads at least as clearly. The functional
form is immutable and states intent; reach for the imperative loop only
when control flow (early break with side effects, fallible steps) makes
it genuinely clearer.

### G-5 — `derive(Debug)` on non-sensitive types; no `Copy` on large types
Derive `Debug` on data types so they print in diagnostics and tests. Do
not derive `Copy` on a large struct (e.g. an inline `[u8; N]` buffer):
an implicit stack copy at every move is a silent cost.

---

For anything else — naming, error handling, module size, the panic
family, comments, the SSOT tables, tests, docs — see
[`CONVENTIONS.md`](CONVENTIONS.md).
