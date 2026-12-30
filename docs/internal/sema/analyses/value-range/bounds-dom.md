# Identical-guard elision — dominance-based bounds check (`bounds_dom`)

**What.** The pass that drops an `arr[i]` guard when an identical guard already ran on every path to it.

**Why.** It proves the guard ran, not what the index is, so it reaches indices no interval can bound.

**How to read it.** The rule, the region the proof travels through, invalidation, then why a `Header` length is stable.

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| `check` (`BoundsCheckPolicy`) on `HirIndexExpr` / `HirLValue::Index` | `bounds_dom` | the identical predicate already ran and did not trap | codegen `mem/index/gep.rs` | stays `Checked`: the guard is emitted |

`hir_analyses/bounds/bounds_dom.rs` (the walk) and
`hir_analyses/bounds/bounds_dom/sig.rs` (the signature algebra and the
invalidation primitives) write the same `check: BoundsCheckPolicy` field
as `range`, from a different kind of proof. `range` proves *what the index
is*; `bounds_dom` proves *that the guard already ran*. It never reasons
about a value at all, which is why it reaches indices no interval can bound
— an element loaded out of another array, a hash, a value read from a
parameter.

| | |
|---|---|
| Schedule row | optional; `requires` `range` and `len_source` (`hir_analyses/schedule_bounds.rs`), runs before `bounds_redundancy` |
| Reads | the `HirLenSource` that `len_source` stamped on each access; the `check` already on it |
| Writes | `check`, only ever to `Elided` |
| Codegen reader | `mem/index/gep.rs`, exactly as for the interval pass |

A **dominating** access is one that every path reaching a later access must
pass first. If that earlier access emitted a guard and did not trap, the later
access's identical guard cannot trap either, so the later one can be elided.

## The rule

A later access `A` drops its guard when an earlier access `D` in the same
**region** would have emitted the identical predicate. Same predicate means
`D`'s surviving `icmp uge idx, len` is literally `A`'s, so if `D` ran and did
not trap, `A` cannot. That is why no lower-bound premise appears: the guard is
**unsigned**, so it discharges `idx < 0` and `idx >= len` in one compare.
(This is the whole difference from its schedule neighbour
`bounds_redundancy`, whose rule compares *different* offsets `v + kD` /
`v + kA` and therefore does need an independent `v >= 0` — a premise
`index_signedness` cannot supply for an index loaded out of an array.)

```text
  D: arr[i]      Checked   emits  icmp uge i, len ─► trap if false   (dominator)
  if (c) {
      x = 1;     write inside a branch: clears the dominator set
  }
  A: arr[i]      Elided    same predicate, already checked on every path
```

"The identical predicate" is read off the stamped
[`HirLenSource`](../lowering-stamps/bounds-and-length.md), the field codegen
itself dispatches the guard on, and the two sources it recognises make
**different signatures** because they compare different things:

| Stamp | Guard codegen emits | Signature | So a proof covers |
|---|---|---|---|
| `Const(n)` | `icmp uge idx, n` | `(n, index)` | any receiver of the same constant length |
| `Header` | `icmp uge idx, load(base + ARRAY_LEN_OFFSET)` | `(base, index)` | the same base place only |
| `Unknown` | none | — | nothing; the access never participates |

The `Const` row is the one that pays on real code, and it is not a new proof:
the base pointer is in the *address computation*, never in the comparison, so
`a[i]` guarded against `8192` already asked the question `b[i]` against `8192`
would ask. That is what makes the struct-of-arrays shape — one index, a row of
same-capacity buffers, many stores in a line — cost one guard instead of one
per buffer. Two *different* constants are two different comparisons and cover
nothing:
[`const_len_dom_distinct_capacity_still_traps.axle`](/tests/samples/compile_pass/bounds/const_len_dom_distinct_capacity_still_traps.axle)
is the sample whose exit code says so.

## The region

One dominator set of `(base, index)` signatures is threaded along a stretch
of code that runs unconditionally, in a fixed order, once:

| Construct | Effect on the region |
|---|---|
| statement → next statement in a block | continues — *k* runs before *k+1* on every path to *k+1* |
| an `if` condition → its `then` / `else` body | continues, inside a pushed frame: what the branch proves dies at the join, what preceded it survives |
| a nested `{ … }` block | continues |
| `break` / `continue` | neutral — evaluates nothing, only truncates the block |
| a loop body | fresh region — the latch may move the index before the next iteration, which this forward walk does not model |
| everything else (`return`, `throw`, `try`, a compiler-inserted release) | clears the set, children re-entered as fresh regions |
| a call, `&&`, `??`, a ternary, a `match` (inside an expression) | clears the set, each child re-entered fresh |

This is what covers the read-then-write pair a guard clause produces —
`if (nd < dist[v]) { dist[v] = nd; }` emits one guard, not two.

## Invalidation

Three kinds of write touch a live proof:

| Write | Effect | Primitive (`bounds_dom/sig.rs`) |
|---|---|---|
| a binding (`Local` / `Param`), a store through a `Field` / `Deref` place (plain, compound or `++` / `--`), an `&x` | every proof is dropped | `clear_all` |
| a `let` rebinding one local | only the proofs that read that local are dropped | `drop_proofs_reading` |
| an element store `arr[i] = …` | nothing: it moves neither the base pointer, the index, nor the compile-time length | `target_invalidates` returns `false` |

Every clear sweeps **every** frame of the scope stack. A write inside a
branch body therefore kills the proof the enclosing region established, and
the pop cannot bring it back. That asymmetry is what makes the pop a sound
merge rather than a guess.

## Why a `Header` length can be trusted between two accesses

The `Header` signature claims that the two sites load the same word. Three
facts make that true:

1. The base place is identical by construction, since it is in the signature.
2. No path between the sites may rewrite it (see *Invalidation*).
3. A buffer's header length is written only by the allocation that produced it,
   and an allocation rebinds the place, which clears the set.

Codegen asserts nothing to LLVM about that word (no `!invariant.load`), so this
proof stands on facts 1 to 3 alone.

`Const` needs none of that: the comparison holds no memory.

Like every stamp on this page it only ever writes `Elided`, so an un-run
pass keeps every guard. An access that is already `Elided` records nothing:
it emits no predicate, and the stamp does not say whether a proof or an
`unsafe` unchecked access removed the guard, so seeding from it could disarm
the guard of a plain `a[i]` below it.

## Evaluation order is an assumption about codegen

The walk descends children in the order codegen evaluates them (an assignment
resolves its target place, and so its guard, before its value), and a
signature enters the set only *after* the access it names. A codegen that
swapped that order would have the walk eliding a guard for an access that now
runs second.
`tests/samples/compile_pass/bounds/assignment_resolves_its_target_before_its_value.axle`
makes the order observable through an exit code.

---

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Dominance across a loop back edge | not modelled: a loop body opens a fresh region, because the latch may move the index | `bounds_dom.rs` `DomElision::process_stmt`, the loop arms of the barrier list |
| A call, `&&`, `??`, a ternary or a `match` inside an expression | a barrier: it clears the set and re-enters each child as a fresh region | `process_expr` barrier arm |

---

## See also

- [range.md](range.md) — the interval-based analysis that proves what an index *is*
- [div-guard.md](div-guard.md) — signed div/mod guard elision
- [interval-domain.md](interval-domain.md) — the lattice
- [../value-range.md](../value-range.md) — parent index
