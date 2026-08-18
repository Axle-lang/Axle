# Identical-guard elision — dominance-based bounds check (`bounds_dom`)

`hir_analyses/bounds_dom/` writes the same `check: BoundsCheckPolicy` field
as `range`, from a different kind of proof. `range` proves *what the index
is*; `bounds_dom` proves *that the guard already ran*. It never reasons
about a value at all, which is why it reaches indices no interval can bound
— an element loaded out of another array, a hash, a value read from a
parameter.

## The rule

A later access `A` drops its guard when an earlier access `D` in the same
**region** named the same base place and the same index expression. Same
expression means codegen would emit the identical predicate on the identical
value, so `D`'s surviving `icmp uge idx, N` is literally `A`'s. That is why
no lower-bound premise appears: the guard is **unsigned**, so it discharges
`idx < 0` and `idx >= N` in one compare. (This is the whole difference from
its schedule neighbour `bounds_redundancy`, whose rule compares *different*
offsets `v + kD` / `v + kA` and therefore does need an independent `v >= 0`
— a premise `index_signedness` cannot supply for an index loaded out of an
array.)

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

A write to a binding, a store through a `Field` / `Deref` place, an `&x`,
and a `let` rebinding of a binding the signature reads can invalidate a live
proof. An **element** store (`arr[i] = …`) does not: it moves neither the
base pointer, the index, nor the compile-time length. Every clear sweeps
**every** frame of the scope stack, so a write inside a branch body kills
the proof the enclosing region established and the pop cannot bring it back
— the asymmetry that makes the pop a sound merge rather than a guess.

## Length

Only a receiver with a compile-time length participates (a static array, or
a `Local` carrying `static_buf_count`), so the two accesses guard against
the same `N`. `buf_count` runs earlier and clears the count on any re-bound
local, so a surviving count names a single-assignment binding. A
runtime-length `T[]` is left `Checked`.

Like every stamp on this page it only ever writes `Elided`, so an un-run
pass keeps every guard.

---

## See also

- [range.md](range.md) — the interval-based analysis that proves what an index *is*
- [div-guard.md](div-guard.md) — signed div/mod guard elision
- [interval-domain.md](interval-domain.md) — the lattice
- [../value-range.md](../value-range.md) — parent index
