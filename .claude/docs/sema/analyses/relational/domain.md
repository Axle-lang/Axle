# The kernel difference-bound domain

`crates/2-sema/axle_sema_kernel/src/relational/mod.rs` — language-agnostic
mechanism (R-09), it never names an Axle type. A relation `hi - lo <= c` is a
weighted edge `lo →(c) hi`, stored as a **sparse** `MapLattice<DiffKey, MaxBound>`
(not a dense DBM):

- `DiffKey { hi: u32, lo: u32 }` — opaque `u32` keys; the kernel ignores their
  meaning.
- `MaxBound(i128): Lattice` — `join` = max (the looser bound survives a merge),
  `POS_INF = i128::MAX` (absent = ⊤), `NEG_INF = i128::MIN` (⊥). Bounded height ⇒
  the fixpoint terminates.
- **κ0** = key `0` = the constant `Zero`: `i >= 0` is `κ0 - i <= 0`, so
  non-negativity rides the same graph.
- `query_diff(dbc, hi, lo, max_hops)` — a hop-capped Bellman–Ford
  (`axle_common::limits::REL_MAX_HOPS`) returning the tightest `hi - lo` bound, or
  `POS_INF` when nothing is proven (conservative). `O(max_hops · E)` over the
  seeded edges only. Each round reads the **previous** round's distances, so the
  answer is exactly the ≤ k-edge bound: relaxing in place would let one round
  cascade an arbitrarily long chain whenever the edge iteration order ran along
  it, making what gets elided depend on the order terms happened to be interned.
- `relax_from(dbc, lo, max_hops)` — the same walk yielding the **whole row** at
  once. Asking for many bounds sharing one subtrahend (a summary, a closure, a
  pre-merge pin) goes through this: one relaxation per *source* rather than one
  per *pair* takes the closure that runs at every CFG node from
  `O(K² · hops · E)` to `O(K · hops · E)`.
- `Graph` (`graph.rs`) is what the walk runs on: the store laid out once as
  out-edge lists over dense node indices. A round relaxes only the out-edges of
  the nodes the previous round improved — a node that did not move offers the
  candidates it already offered, each applied or beaten, so the ≤ k-edge answer
  and the `BudgetUse` verdict are those of scanning every edge. Several rows over
  one store share one `Graph`; `pin_pairs`, which tightens the store between its
  rows, mirrors each pinned edge into the graph with `Graph::tighten` instead of
  laying it out again. `relax_from` builds a `Graph` for its one row.

The zone transfers the Axle side needs are also kernel primitives (language-
agnostic, each property-tested against a brute-force oracle like `query_diff`):
`tighten` (single-edge meet — keep the smaller bound), `forget_keys` (project
out a reassigned/killed variable — only ever loosens), `eliminate_key` (the
*exact* single-variable projection: compose every `x → key → y` path into a
direct `x → y` edge, then forget `key`, so a bound held only transitively through
a rebound variable survives — the Fourier–Motzkin/zone "project one clock" step,
property-tested to leave every surviving-pair query unchanged), `shifted_edges`
(the `x := x + c` transfer, returned for re-assertion after the kill), and
`close_over` (`= tighten_into ∘ summarize` — materialise every transitive
difference among a key set as a direct edge so a relation survives the sparse
syntactic merge). The interprocedural trio `summarize` / `rename` / `tighten_into` lives beside them
(`summary.rs`), as do `tighten_all` (a batch narrow — a plain `set` loop lets a
looser edge clobber a tighter one by arrival order), `lower_edges` (the half of a
key's relations that survives an unquantified upward move) and `pin_pairs` (see
§3). `KeyIntern` is the term→key table: sentinel reserved at key 0, a hard cap
refused conservatively, and **deterministic** iteration, so the key space cannot
vary run to run. `axle_sema` holds only the HIR→key *mapping* and *policy*; the
graph algebra is entirely kernel.

Two kernel fixpoint drivers run *downward*, for facts a least fixpoint from
"nothing proven" can never bootstrap because they are mutually inductive with no
base case: `dataflow::gfp` refines a candidate set to its largest
self-consistent subset (used by the class-invariant verify and the positivity
tier), and `dataflow::loop_invariant` applies the same guess-and-verify around a
loop — assume at the header, verify at the back edge. The latter drives the
whole-program tier (see [interprocedural.md](interprocedural.md)).

Rejected: a dense zone/DBM (`O(V³)` closure + densifying merge = a compile-time
cost the pass cannot pay).

## The Axle→kernel mapping — `terms.rs`, `decompose.rs`

`terms.rs` owns the vocabulary (`Term`, `Place`, `Rel`) and the `KeyMap`
interning table; `decompose.rs` owns the *policy* that reads an HIR condition
into difference constraints. `Term = Zero | Local(u32) | Param(u32) | Len(Place)
| Field(u32) | FieldLen(u32)
| ContainerSize(Place) | PlaceField(Place,u32) | PlaceFieldLen(Place,u32)` maps
an HIR shape onto an opaque key via `KeyMap` (capped at
`axle_common::limits::REL_MAX_KEYS`). `self` is `SelfExpr`, or the parameter
`HirFunction::receiver_param` names — `is_self` reads that fact rather than
presuming `Param(0)`, because a `static fn` (whose `Param(0)` is an ordinary
argument) and a free function have no receiver at all. `Field(i)` /
`FieldLen(i)` are **self**-rooted; `PlaceField(place,i)` / `PlaceFieldLen(place,i)`
are their place-rooted generalisation — the same field / buffer-length relation
off *any* bare place, so `arr.count` on a parameter and `v.count` on a
constructed local carry the field terms `self.count` does. This is what lets a
verified class invariant instantiate onto **any** instance (a param at entry, a
local at its `new C()` construction node), not only `self`. `ContainerSize(place)`
is the logical `.size()` (vs the physical `Len`). `decompose` (`decompose.rs`)
turns a comparison (threading `&&` / `||` / `!`) into difference constraints;
`seed_assign` (`seed.rs`) turns `target = rhs` into the equality / modulo-upper /
malloc-length edges it proves.

## See also

- [dataflow.md](dataflow.md) — the CFG and forward transfer that reads from the domain
- [../relational.md](../relational.md) — routing index
