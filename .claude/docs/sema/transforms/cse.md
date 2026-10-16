# `cse` — intra-block common-subexpression elimination

`hir_passes/redundancy/cse/` (`mod.rs` driver, `key.rs` fingerprints, `writes.rs`
availability). Within a single block, `cse` computes a repeated pure-arithmetic
subexpression **once**, into a temporary, and reuses that temporary at every later
occurrence. Its result is a smaller and cheaper HIR, and it saves the work of
recomputing the value.

## Example

```axle
let total = (r * 3) + (r * 3);     // r * 3 computed twice
```

becomes, in the HIR (the temporary is named `_cse` and is not writable in source):

```axle
let _cse = r * 3;
let total = _cse + _cse;            // computed once
```

Availability is positional. The same subexpression after a write to one of its
operands is a different value, so it is not merged:

```axle
let a = (r * 3) + 1;
r = 0;                              // r is written here
let b = (r * 3) + 1;                // not merged with a: its value changed
```

## Candidacy (all required)

A subexpression is a candidate only when:

- It is a **non-trivial pure-arithmetic tree** — `Unary` / `ArithBinary`
  / `BitBinary` / `CmpBinary` over locals / params / `self` / literals.
  No memory reads, calls, or allocations.
- It contains **no `Div` / `Mod`**, so materialising it once before the
  first use never moves a divide-by-zero trap.
- **No operand it reads is written at or before that occurrence.** The
  `WriteWindow` in `writes.rs` records each binding's earliest writing statement
  index. Occurrences that all precede that index share one write-free window, and
  an occurrence after it forms no key. The collector descends through nested
  blocks, so a nested `if` or loop that writes `r` attributes the write to the
  enclosing index. It also poisons every address-taken binding at any statement
  that can write memory (a store through a place, a call, an allocation). That
  closes the hole an escaped `&x` would otherwise open.

Under those rules every textual occurrence evaluates to the same value. The single
temporary, inserted just before the statement of the first occurrence, holds
exactly that value.

## Algorithm (value numbering)

A structural `Key` (`key.rs`) fingerprints each subexpression. It excludes the span
and the node id. Floats are keyed by their bit pattern, so `-0.0` and `+0.0` stay
apart. A numeric literal also carries a width tag, and a comparison carries its
signedness witness, so two structurally equal trees that differ in result width
or in ordering never merge.

Two passes run over each block:

1. **Count.** Each key is counted across every statement's top-level value
   expression. Keys seen at least twice qualify.
2. **Emit and replace.** For each statement, `let cseN = <subexpr>;` is emitted
   before it for each newly-seen repeated key. Then each occurrence in that
   statement is replaced by a read of the temporary.

## Scope (intra-block)

Candidates are gathered from a statement's **top-level value**: the initialiser of
a `let x = init`, the right-hand side of an assignment, an expression statement, or
a `return e`. They are also gathered from an `if` or `while` **condition**. A
guard's arithmetic dominates the reuses after it, and the write window rejects it
when the loop writes its operands.

The descent reaches arithmetic nested under a **read-only carrier**: an `Index`'s
index, a `Call`'s arguments, a `Cast`'s operand, or a `Field`'s receiver. Each is
entered only when `HirExpr::is_read_only_expr` holds, so nothing is hoisted across
a side effect (`read_only_carrier_children` in `cse/mod.rs`).

The descent never enters a nested block, an `if` body, a ternary, a match, or a
short-circuit operand. The visitor recurses bottom-up, so each nested block is
processed independently. The shared `HirExpr::trivial_leaf_children` predicate that
LICM reads is left untouched.

## `HirNodeId` duplication contract

The temporary's initialiser is a clone of the first occurrence, so its
parser-assigned node ids appear twice. This is safe because a candidate is pure
arithmetic and never a `Call`. The page states that calls are the only nodes keyed
by id in `tail_call_sites`, and that `auto_vectorize` holds the same contract.

> **Unverified:** the `tail_call_sites` keying and the `auto_vectorize` contract.
> The memo and the clearing rule were checked; these two were not traced.

The structural key memo is keyed on the node's heap **address**, never on its
`HirNodeId`. The zero placeholder is shared by many structurally different nodes,
so keying on the id would serve one node's key for another. The memo is cleared
whenever a statement moves, so a hit always resolves to the identical node. A
temporary left single-use after rewriting is removed by the following `dce`.

## Commutative operands

`a + b` and `b + a` fingerprint alike. The two sub-keys of a commutative operator
are sorted into a canonical order. The operators covered are integer `Add` and
`Mul`, `And`, `Or`, `Xor`, and `Eq` / `NotEq`. The last pair agrees on every input,
NaN included. Float `Add` and `Mul` opt out. They commute in IEEE-754, but the NaN
payload a unit propagates for `a + b` versus `b + a` is implementation-defined.
Associativity is never normalised, for any type.

## Pipeline placement

`cse` runs in `run_post_check` right after `licm`, and before `dce`. A
licm-hoisted invariant is itself a candidate, and the single-use temporary it may
leave is cleaned up by `dce`. `strength_reduce` runs later still, after
`auto_vectorize`, so it canonicalises the shapes `cse` leaves, and not the reverse.
`cse` is disabled on the LSP path, because it rewrites user expressions into
synthesised temporaries.

## See also

- [`overview.md`](overview.md) — full transforms pipeline
- [`licm.md`](licm.md) — runs right before

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Subexpressions spanning blocks, `if` bodies, ternaries, match arms or short-circuit operands | Not implemented. The descent stops at nested blocks, and each block is processed on its own. | the block-level `cse_run` in `cse/mod.rs`, with a dominance fact from the caller |
| Inter-block CSE (a value repeated across two blocks) | Not implemented. | a dominance-aware availability pass; not present in the tree |
| `Div` / `Mod`, memory reads, calls, allocations | Excluded by design. A trap is not a value, a read can change between occurrences, and a call or allocation has an effect. | not a plug-in point; the exclusion is the soundness argument |
