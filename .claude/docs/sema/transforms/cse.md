# `cse` — intra-block common-subexpression elimination

`hir_passes/redundancy/cse/` (`mod.rs` driver + `key.rs` + `writes.rs`). Within a single block, computes a repeated
pure-arithmetic subexpression **once** into a temporary and reuses it.

## Example

```axle
let total = (r * 3) + (r * 3);     // r * 3 computed twice
```
becomes:
```axle
let cse0 = r * 3;
let total = cse0 + cse0;            // computed once
```

## Candidacy (all required)

A subexpression is a candidate only when:

- It is a **non-trivial pure-arithmetic tree** — `Unary` / `ArithBinary`
  / `BitBinary` / `CmpBinary` over locals / params / `self` / literals.
  No memory reads, calls, or allocations.
- It contains **no `Div` / `Mod`**, so materialising it once before the
  first use never moves a divide-by-zero trap.
- **No operand it reads is written at or before that occurrence** — the
  position-sensitive window (`WriteWindow`, F2) records each binding's
  earliest writing statement index; occurrences that all precede it share
  one write-free window, and an occurrence after it forms no key. The
  collector descends through nested blocks, so a nested `if` / loop writing
  `r` attributes the write to the enclosing index, and it poisons every
  address-taken binding at any statement that can write memory (a store
  through a place, a call, an allocation) — closing the hole an escaped
  `&x` would otherwise open.

Under those rules every textual occurrence evaluates to the same value,
and the single temporary — inserted just before the statement of the
first occurrence — holds exactly that value.

## Algorithm (value numbering)

A structural `Key` hashes each subexpression, **excluding span and node
id** (float literals key on their bit pattern, so `-0.0` ≠ `+0.0`). Two
passes: (1) count each key across every statement's top-level value
expression; keys seen ≥ 2 qualify. (2) for each statement, emit
`let cseN = <subexpr>;` before it for newly-seen repeated keys, then
replace each occurrence in that statement with a read of the temporary.

## Scope (intra-block)

Candidates are gathered from a statement's **top-level value** —
`let x = init`, an assignment RHS, an expression statement, a `return e`
— **and** from an `if` / `while` **condition** (F5: a guard's arithmetic
dominates the reuses after it, and F2 disqualifies it when the loop writes
its operands). The descent reaches the arithmetic nested under a
**read-only carrier** — `Index.idx`, `Call.args`, `Cast.expr`,
`Field.receiver` (F1) — gated by `HirExpr::is_read_only_expr`, so nothing
is hoisted across a side effect. It never enters a nested block / `if`
body / ternary / match / short-circuit operand: the visitor recurses
bottom-up, so each nested block is CSE'd independently. This F1 descent is
local to CSE — the shared `HirExpr::trivial_leaf_children` predicate LICM
reads is left untouched.

## `HirNodeId` duplication contract

The temporary's initialiser is a clone of the first occurrence, so its
parser-assigned node ids appear twice. Safe because a candidate is pure
arithmetic — never a `Call`, the only kind keyed by id in
`tail_call_sites` — mirroring the `auto_vectorize` contract. The F7 key
memo keys on node identity (address), never on `HirNodeId` (the zero
placeholder is shared by many structurally distinct nodes), and is cleared
whenever a statement moves, so a hit is always the identical node. A
temporary left single-use after rewriting is removed by the following
`dce`.

## Commutative operands

`a + b` and `b + a` fingerprint alike: the two sub-keys of a commutative
operator are sorted into a canonical order. That covers integer `Add` /
`Mul`, `And` / `Or` / `Xor`, and `Eq` / `NotEq` (which agree on every
input, NaN included). Float `Add` / `Mul` opt out — they commute in
IEEE-754, but the NaN payload a unit propagates for `a + b` versus
`b + a` is implementation-defined. Associativity is never normalised for
any type.

## Not wired

- Div / Mod, memory reads, calls, allocations.
- Subexpressions spanning blocks / ifs / ternaries / match arms.
- Inter-block CSE (a value repeated across two blocks is not shared).

## Pipeline placement

Runs in `run_post_check` right after `licm`, before `dce`: a
licm-hoisted invariant is itself a candidate, and the single-use temp it
may leave is cleaned up by dce. `strength_reduce` runs later still (after
`auto_vectorize`), so it canonicalises the shapes cse leaves, not the
reverse. Disabled on the LSP path — it rewrites user expressions into
synthesised temporaries.

## See also

- [`overview.md`](overview.md) — full transforms pipeline
- [`licm.md`](licm.md) — runs right before
