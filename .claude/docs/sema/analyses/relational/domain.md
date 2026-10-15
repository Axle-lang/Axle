# The kernel difference-bound domain

`crates/2-sema/axle_sema_kernel/src/relational/mod.rs` — the language-agnostic
mechanism (R-09): it never names an Axle type. A relation `hi - lo <= c` is a
weighted edge `lo →(c) hi`, held in a **sparse** `MapLattice<DiffKey, MaxBound>`
rather than a dense DBM.

## The store and its primitives

| Item | Shape | What it is |
|---|---|---|
| `DiffKey` | `{ hi: u32, lo: u32 }` | opaque keys — the kernel ignores their meaning |
| `MaxBound` | `i128` under a `Lattice` | `join` = max, so the **looser** bound survives a merge |
| `POS_INF` | `i128::MAX` | an absent edge: ⊤ |
| `NEG_INF` | `i128::MIN` | ⊥ |
| **κ0** | the key `0` | the constant `Zero` — `i >= 0` reads as `κ0 - i <= 0`, so non-negativity rides the same graph |

The bound's height is bounded, so the fixpoint terminates.

## Queries

| Door | Answers | Cost |
|---|---|---|
| `query_diff(dbc, hi, lo, max_hops)` | the tightest `hi - lo` bound, or `POS_INF` when nothing is proven (the conservative answer) | `O(max_hops · E)` over the seeded edges |
| `relax_from(dbc, lo, max_hops)` | the **whole row** at once — every bound sharing one subtrahend | one relaxation per *source* instead of per *pair* |

`query_diff` is a hop-capped Bellman–Ford (`axle_common::limits::REL_MAX_HOPS`).
Each round reads the **previous** round's distances, so the answer is exactly the
≤ k-edge bound: relaxing in place would let one round cascade an arbitrarily long
chain whenever the edge iteration order ran along it, and what gets elided would
then depend on the order terms happened to be interned.

`relax_from` exists for the callers that ask many bounds against one subtrahend —
a summary, a closure, a pre-merge pin. Taking the closure that runs at every CFG
node from one relaxation per *pair* to one per *source* moves it from
`O(K² · hops · E)` to `O(K · hops · E)`.

## `Graph` — the layout the walk runs on

`graph.rs` lays the store out once as out-edge lists over dense node indices. A
round relaxes only the out-edges of the nodes the previous round improved: a node
that did not move offers the candidates it already offered, each applied or
beaten, so the ≤ k-edge answer and the `BudgetUse` verdict are those of scanning
every edge.

Several rows over one store share one `Graph`. `pin_pairs` — which tightens the
store between its rows — mirrors each pinned edge into the graph with
`Graph::tighten` rather than laying it out again; `relax_from` builds a `Graph`
for its one row.

## The transfers

Kernel primitives, each property-tested against a brute-force oracle like
`query_diff`:

| Transfer | Effect |
|---|---|
| `tighten` | single-edge meet — keep the smaller bound |
| `forget_keys` | project out a reassigned / killed variable; only ever loosens |
| `eliminate_key` | the *exact* single-variable projection: compose every `x → key → y` path into a direct `x → y` edge, then forget `key` |
| `shifted_edges` | the `x := x + c` transfer in unbounded integers, for a quantity that cannot wrap |
| `shifted_wrapping_edges` | the same transfer for a machine integer of a given `IntKind`: keeps only the edges still true of the wrapped sum, reading the no-wrap proof off the state |
| `loosest_guarantee` | the bound every one of a family of sites guarantees — an empty family, or one unrelated site, guarantees nothing |
| `checked_access_edges` | the pair `κ0 - index <= 0`, `index - length <= -1` a guarded access leaves behind once it falls through |
| `close_over` | `= tighten_into ∘ summarize` — materialise every transitive difference among a key set as a direct edge, so a relation survives the sparse syntactic merge |

`eliminate_key` is the Fourier–Motzkin / zone "project one clock" step; it exists
so a bound held only transitively through a rebound variable survives.
`checked_access_edges` is arithmetic only — the caller decides that a guard exists
and that neither key was rewritten.

Three more live beside them or in `summary.rs`:

| Item | Effect |
|---|---|
| `summarize` / `rename` / `tighten_into` | the interprocedural trio (`summary.rs`) |
| `tighten_all` | a batch narrow — a plain `set` loop lets a looser edge clobber a tighter one by arrival order |
| `lower_edges` | the half of a key's relations that survives an unquantified upward move |
| `pin_pairs` | tightens the store between its rows, mirroring each pinned edge into the `Graph` above |

## Key interning

`KeyIntern` is the term→key table: the sentinel is reserved at key 0, a hard cap
is refused conservatively, and iteration is **deterministic**, so the key space
cannot vary run to run.

`axle_sema` holds only the HIR→key *mapping* and *policy*; the graph algebra is
entirely kernel.

## The downward fixpoint drivers

Two kernel drivers run *downward*, for facts a least fixpoint from "nothing
proven" can never bootstrap — they are mutually inductive with no base case:

| Driver | Guess-and-verify shape | Used by |
|---|---|---|
| `dataflow::gfp` | refine a candidate set to its largest self-consistent subset | the class-invariant verify, the positivity tier |
| `dataflow::loop_invariant` | assume at the header, verify at the back edge | the whole-program tier ([interprocedural.md](interprocedural.md)) |

## Rejected

A dense zone / DBM — an `O(V³)` closure plus a densifying merge is a compile-time
cost the pass cannot pay.

## The Axle→kernel mapping — `terms.rs`, `decompose.rs`

| Module | Owns |
|---|---|
| `terms.rs` | the vocabulary (`Term`, `Place`, `Rel`) and the `KeyMap` interning table |
| `decompose.rs` | the *policy* that reads an HIR condition into difference constraints |

```text
Term = Zero | Local(u32) | Param(u32) | Len(Place) | Field(u32) | FieldLen(u32)
     | ContainerSize(Place) | PlaceField(Place,u32) | PlaceFieldLen(Place,u32)
```

A `Term` maps an HIR shape onto an opaque key through `KeyMap`, capped at
`axle_common::limits::REL_MAX_KEYS`.

**`self` is a fact, not a position.** It is `SelfExpr`, or the parameter
`HirFunction::receiver_param` names — `is_self` reads that fact rather than
presuming `Param(0)`, because a `static fn` (whose `Param(0)` is an ordinary
argument) and a free function have no receiver at all.

**Two rootings of the same pair of terms.**

| Term | Rooted at | Reaches |
|---|---|---|
| `Field(i)`, `FieldLen(i)` | **self** | the receiver's own field / buffer length |
| `PlaceField(place,i)`, `PlaceFieldLen(place,i)` | **any bare place** | the same relations off any place, so `arr.count` on a parameter and `v.count` on a constructed local carry what `self.count` does |

That generalisation is what lets a verified class invariant instantiate onto
**any** instance — a param at entry, a local at its `new C()` construction node —
not only `self`.

`ContainerSize(place)` is the logical `.size()`, where `Len` is the physical
length.

`decompose` turns a comparison (threading `&&` / `||` / `!`) into difference
constraints; `seed_assign` (`seed.rs`) turns `target = rhs` into the equality /
modulo-upper / malloc-length edges it proves.

## See also

- [dataflow.md](dataflow.md) — the CFG and forward transfer that reads from the domain
- [../relational.md](../relational.md) — routing index
