# `cse` — intra-block common-subexpression elimination

**What.** Computes a repeated pure-arithmetic subexpression once, into a
temporary, within one block.

**Why.** One evaluation replaces several, so the HIR is smaller and cheaper.

**How to read it.** The example, then candidacy, how two occurrences are "the
same", why a write ends availability, and where the pass sits.

`hir_passes/redundancy/cse/`:

| File | Role |
|---|---|
| `mod.rs` | the driver: count keys, emit temporaries, replace occurrences |
| `key.rs` | the structural fingerprint (`Key`) and its address-keyed memo |
| `writes.rs` | the position-sensitive availability model (`WriteWindow`) |

It runs over every user function (`iter_user_functions_mut`).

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

| Requirement | Why |
|---|---|
| A non-trivial pure-arithmetic tree: a `Unary` / `ArithBinary` / `BitBinary` / `CmpBinary` root over locals, params, `self` and literals | no memory read, call or allocation, so evaluating once loses no effect; a bare leaf is free to recompute |
| No `Div` / `Mod` in it that can trap (`HirArithBinary::division_cannot_trap` is false) | materialising it once before the first use never moves a trap: a trap is not a value. A float division, a literal divisor other than `0` / `-1`, and a divisor the stamps prove `>= 1` (`DivGuard::ProvenPositiveDivisor`, `MagicMultiplyProvenPositive`) cannot trap for any dividend, so they are keyed like any other arithmetic. The same holds for `+ - *`: the key does not carry the overflow proof, so one that `HirArithBinary::can_trap_on_overflow` says can abort (an unproven plain operation under a trapping policy) is not keyed, else it would merge with a proven sum of the same operands and drop the abort |
| No operand it reads is written at or before that occurrence | every textual occurrence then evaluates to the same value |

The third rule is the `WriteWindow` in `writes.rs`. It records each binding's earliest
writing statement index.

- Occurrences that all precede that index share one write-free window.
- An occurrence after it forms no key.
- The collector descends through nested blocks, so a nested `if` or loop that writes
  `r` attributes the write to the enclosing index.

It also poisons every address-taken binding (`axle_sema_facts::place::addr_taken`) at
any statement that can write memory. Such a statement is a store through a place, a
bulk array statement, a release, a call, or an allocation. The classifier is
`crates/2-sema/axle_sema_passes/src/hir_passes/write_effects.rs`, the same one `licm`
uses.

That closes the hole an escaped `&x` would otherwise open. It counts every call,
because the pass holds no purity facts. A false positive costs a missed merge, never a
stale value.

Under those rules the single temporary, inserted just before the statement of
the first occurrence, holds exactly the value every occurrence would compute.

## Algorithm (value numbering)

A structural `Key` (`key.rs`) fingerprints each subexpression.

| Key property | Rule |
|---|---|
| Excluded | the span and the node id |
| Float literals | keyed by bit pattern, so `-0.0` and `+0.0` stay apart |
| Numeric literals | carry a tag derived from the type's width **and** signedness, so `100000 * 100000` as `i64` and as `i32`, or `100 : i32` and `100 : u32`, never merge |
| Comparisons | carry their signedness witness, so equal trees of different ordering never merge |
| `+ - *` | carry their overflow meaning, so a plain `a + b` and `a.wrappingAdd(b)` never merge |

Two passes run over each block:

1. **Count.** Each key is counted across every statement's candidate values.
   Keys seen at least twice qualify.
2. **Emit and replace.** For each statement, `let _cse = <subexpr>;` is emitted
   before it for each newly-seen repeated key. Then each occurrence in that
   statement is replaced by a read of the temporary.

## Scope (intra-block)

Candidates are gathered from a statement's **top-level value**: the initialiser of
a `let x = init`, the right-hand side of an assignment or compound assignment, an
expression statement, or a `return e`. They are also gathered from an `if` or
`while` **condition**. A guard's arithmetic dominates the reuses after it, and the
write window rejects it when the loop writes its operands.

The descent reaches arithmetic nested under a **read-only carrier**: an `Index`'s
index, a `Call`'s arguments, a `Cast`'s operand, or a `Field` / `SafeField` receiver. Each is
entered only when `HirExpr::is_read_only_expr` holds, so nothing is hoisted across
a side effect (`read_only_carrier_children` in `cse/mod.rs`).

The descent never enters a nested block, an `if` body, a ternary, a match, or a
short-circuit operand. The visitor recurses bottom-up, so each nested block is
processed independently. The shared `HirExpr::trivial_leaf_children` predicate that
LICM reads is left untouched.

## `HirNodeId` duplication contract

The temporary's initialiser is a clone of the first occurrence, so its
parser-assigned node ids appear twice. This is safe because a candidate is pure
arithmetic and never a `Call`, and the id-keyed tables that survive
(`nonneg_values`, `discharged_faults`, …) key on index, argument and call nodes
a candidate never contains. `auto_vectorize` relies on the same contract, and
its `walk.rs` module doc states it.

The structural key memo is keyed on the node's heap **address**, never on its
`HirNodeId`. The zero placeholder is shared by many structurally different nodes, so
keying on the id would serve one node's key for another.

The memo is cleared whenever a statement moves, so a hit always resolves to the
identical node.

A temporary left single-use after rewriting is removed by the following `dce`.

## Commutative operands

`a + b` and `b + a` fingerprint alike. The two sub-keys of a commutative operator
are sorted into a canonical order.

| Commutative | Not normalised |
|---|---|
| integer `Add` and `Mul`; `And`, `Or`, `Xor`; `Eq` / `NotEq` | float `Add` / `Mul`; ordered comparisons; every other operator |

`Eq` / `NotEq` agree on every input, NaN included. Float `Add` and `Mul` opt out:
they commute in IEEE-754, but the NaN payload a unit propagates for `a + b`
versus `b + a` is implementation-defined, and the pass never trades a bit
pattern for a saved instruction. Associativity is never normalised, for any type.

## Pipeline placement

`cse` is a row of the post-check table (`run_post_check`,
`hir_passes/transforms_schedule/post_check.rs`), `PassTier::Optimise`:

```text
  … peephole_cleanup ──► div_guard ──► licm ──► cse ──► dce ──► … auto_vectorize
                                                                       │
                                                                       ▼
                                                    gather_prefetch, strength_reduce
```

| Neighbour | Relation |
|---|---|
| `div_guard` | `cse` `requires` it: the stamp is what `division_cannot_trap` reads, so a division by a literal or by a bounded slot whose window floor is `>= 1` is keyed and shared like any other arithmetic. A divisor proved only by `range` is stamped after `cse` and is not shared here |
| `licm` | `cse` `requires` it: a licm-hoisted invariant is itself a candidate |
| `dce` | `requires` `cse`: the single-use temporary `cse` may leave is cleaned up there |
| `strength_reduce` | runs later, after `auto_vectorize`, so it canonicalises the shapes `cse` leaves, and not the reverse |

`cse` is disabled on the LSP path (`SPAN_REWRITING` in `hir_passes/config.rs`),
because it rewrites user expressions into synthesised temporaries.

Guard: the unit tests of `cse/mod.rs` and `cse/key.rs`.

## See also

- [`overview.md`](overview.md) — full transforms pipeline
- [`licm.md`](licm.md) — runs right before

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Subexpressions spanning blocks, `if` bodies, ternaries, match arms or short-circuit operands | Not implemented. The descent stops at nested blocks, and each block is processed on its own. | the block-level `cse_run` in `cse/mod.rs`, with a dominance fact from the caller |
| Inter-block CSE (a value repeated across two blocks) | Not implemented. | a dominance-aware availability pass; not present in the tree |
| A `Div` / `Mod` that can trap, memory reads, calls, allocations | Excluded by design. A trap is not a value, a read can change between occurrences, and a call or allocation has an effect. | not a plug-in point; the exclusion is the soundness argument |
