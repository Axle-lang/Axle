# The kernel difference-bound domain

`crates/2-sema/axle_sema_kernel/src/relational/mod.rs` — language-agnostic
mechanism (R-09), it never names an Axle type. A relation `hi - lo <= c` is a
weighted edge `lo →(c) hi`, stored as a **sparse** `MapLattice<DiffKey, MaxBound>`
(not a dense DBM):

| Component | Type | Role |
|---|---|---|
| `DiffKey { hi: u32, lo: u32 }` | Keys | Opaque pairs; the kernel ignores their meaning |
| `MaxBound(i128)` | Lattice | `join` = max (looser bound wins); `POS_INF = i128::MAX` (⊤), `NEG_INF = i128::MIN` (⊥); bounded height ⇒ fixpoint terminates |
| **κ0** = key `0` = constant | Special node | `i >= 0` encodes as `κ0 - i <= 0`; non-negativity shares the graph |
| `query_diff(dbc, hi, lo, max_hops)` (cap: `axle_common::limits::REL_MAX_HOPS`) | Query | Hop-capped Bellman–Ford; answers tightest `hi - lo` bound or `POS_INF` (unproven); `O(max_hops · E)` |
| `relax_from(dbc, lo, max_hops)` | Bulk query | Yields entire row at once; cost amortised from `O(K² · hops · E)` to `O(K · hops · E)` |

The zone transfers the Axle side needs are kernel primitives (language-agnostic,
each property-tested against a brute-force oracle like `query_diff`):

| Transfer | Effect | When used |
|---|---|---|
| `tighten` | Single-edge meet: keep the smaller bound | Constraint refinement |
| `forget_keys` | Project out a reassigned/killed variable (only loosens) | Variable kill / reassignment |
| `eliminate_key` | Exact single-variable projection: compose `x → key → y` paths into `x → y`, then forget `key` | Rebound variables (Fourier–Motzkin / zone projection) |
| `shifted_edges` | Transfer `x := x + c` (return for re-assertion after kill) | Loop counter increment |
| `close_over` | Materialise every transitive difference as direct edge for sparse merge | Pre-merge closure |
| `summarize` / `rename` / `tighten_into` | Interprocedural trio (keep both bounds at merge) | Summary derivation and call-site substitution |
| `tighten_all` | Batch narrow (deterministic tight-wins merge) | Multi-edge tightening |
| `lower_edges` | Survivable half of a key's relations in upward move | Interprocedural projection |
| `pin_pairs` | Pinned subset for precision (see §3) | High-impact bounds | `KeyIntern` is the term→key table: sentinel reserved at key 0, a hard cap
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
into difference constraints — `extract::base_term` peels an expression down to
the term it denotes, `decompose::peel_widening_int_cast` sees through a widening
cast so `i as i64 < n` still yields the relation on `i`, and `record::shift_key`
carries a constant offset onto the key rather than losing it. `Term = Zero | Local(u32) | Param(u32) | Len(Place)
| Field(u32) | FieldLen(u32)
| ContainerSize(Place) | PlaceField(Place,u32) | PlaceFieldLen(Place,u32)` maps
an HIR shape onto an opaque key via `KeyMap` (capped at
`axle_common::limits::REL_MAX_KEYS`). `self` is `SelfExpr` **or** `Param(0)`
(`is_self`) — sema lowers a method body's receiver to `Param(0)`. `Field(i)` /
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
