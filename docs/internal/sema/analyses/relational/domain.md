# The kernel difference-bound domain

**What.** The language-agnostic difference-bound store the relational pass
reasons in, its queries and transfers, and the Axle side that maps HIR onto it.

**Why.** An interval holds one value's range; only a relation between two values
can say `i < n <= len`.

**How to read it.** The idea, the store, the queries, the transfers, then the
HIR-to-key mapping.

| Question | Section |
|---|---|
| What does a query answer, and how far does it look? | [queries](#queries) |
| Which primitive updates the state? | [the transfers](#the-transfers) |
| Which HIR shape becomes a key? | [the Axle to kernel mapping](#the-axlekernel-mapping) |
| What does a store kill? | [kills](#what-a-store-kills) |

| In the code | File | Entry point |
|---|---|---|
| the store | `crates/2-sema/axle_sema_kernel/src/relational/mod.rs` (R-09: names no Axle type) | `Dbc`, `query_diff` |
| the vocabulary | `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/domain/terms.rs` | `Term`, `KeyMap` |

It runs inside the `relational` row of the analyses table, once per solved unit.

## The idea

A **difference bound** is a fact of the form `hi − lo ≤ c`, where `hi` and `lo`
are two variables and `c` is a constant. Such facts express the relations the
bounds check needs, such as `i < n` (`i − n ≤ −1`) or `n ≤ len` (`n − len ≤ 0`),
and they compose cheaply. The whole domain is a directed graph:

- every variable is a **node**;
- every fact `hi − lo ≤ c` is an **edge** `lo → hi` of weight `c`.

```text
   lo ──(c)──▶ hi          meaning:  hi − lo ≤ c

   len ──(0)──▶ n ──(−1)──▶ i
         n − len ≤ 0     i − n ≤ −1

   path  len → n → i  has weight  0 + (−1) = −1
   so    i − len ≤ −1, i.e. i < len
```

Two variables are related when a path joins them. A query such as "is
`i − len ≤ −1`?" walks the graph from `len` to `i`, which is a Bellman–Ford
walk.

The kernel stores the graph **sparsely**: only the edges the program seeded
are kept. A **dense** zone (a full matrix of every pair) is rejected, because
closing it costs `O(V³)` per merge and fills every entry.

## The store and its primitives

| Item | Shape | What it is |
|---|---|---|
| `DiffKey` | `{ hi: u32, lo: u32 }` | opaque keys — the kernel ignores their meaning |
| `MaxBound` | a `limit: i128` under a `Lattice` | `join` = max, so the **looser** bound survives a merge |
| `POS_INF` | `i128::MAX` (from the interval lattice) | an absent edge: ⊤ |
| `NEG_INF` | `i128::MIN` | ⊥, a contradictory edge |
| **κ0** | the key `SENTINEL_KEY` (`0`) | the constant zero — `i >= 0` reads as `κ0 - i <= 0`, so non-negativity rides the same graph |

The store is the type `Dbc = MapLattice<DiffKey, MaxBound>`.

- A merge keeps the **looser** bound, so only an edge on every path survives.
- `widen` sends a loosening bound straight to ⊤ (dropped), so a key moves at most
  `NEG_INF → finite → POS_INF` and the fixpoint terminates.

## Queries

| Door | Answers | Cost |
|---|---|---|
| `query_diff(dbc, hi, lo, max_hops)` | the tightest `hi - lo` bound, or `POS_INF` when nothing is proven (the conservative answer) | `O(max_hops · E)` over the seeded edges |
| `query_diff_bound(dbc, hi, lo, max_hops)` | the proof form of the same question: `Proven` / `Unproven` / `Infeasible` | same |
| `relax_from(dbc, lo, max_hops)` | the **whole row** at once — every bound sharing one subtrahend (read with `row_bound`) | one relaxation per *source* instead of per *pair* |

**A caller about to elide a check uses the proof form.** A contradictory store
entails every bound, so read as a number it would discharge anything.

- `Infeasible` answers a ⊥ edge in the walk, or a negative cycle through the source.
- A negative cycle that the row never routes through its source is not detected.
- A store holding nothing answers `Unproven` without laying out a graph.
- `query_diff_bound_traced` also says whether the walk `Converged` or was
  `Exhausted`, so a diagnostic can tell "no budget helps" from "ask with more".

`query_diff` is a hop-capped Bellman–Ford:

- the cap is `axle_common::limits::REL_MAX_HOPS` (`4`), sized for the designed
  chains (an index guard, a length relation, the `≥ 0` composition through κ0);
- each round reads the **previous** round's distances, so the answer is exactly
  the bound through at most *k* edges;
- relaxing in place would make the answer depend on the order terms were interned;
- a cap only ever *raises* an answer, so it stays a sound upper bound.

`relax_from` serves every caller that asks many bounds against one subtrahend:
`query_diff` itself, the satisfiability test (`feasibility.rs`), the wrapping
shift in `step.rs` and the scaling transfer in `zone.rs`. Going from one
relaxation per *pair* to one per *source* takes the work from `O(K² · hops · E)`
to `O(K · hops · E)`, for `K` keys.

### Worked query

For the graph above, `query_diff(dbc, i, len, 2)` asks for `i − len` and relaxes
from the subtrahend `len`:

```text
round 0   dist(len) = 0
round 1   n   via len→n (0)   dist(n) = 0
round 2   i   via n→i (−1)    dist(i) = −1     ⇒  i − len ≤ −1  (proven)
```

With `max_hops = 1` the answer would be `POS_INF`, since `i` lies two edges away.

## `Graph` — the layout the walk runs on

`Graph` lays the store out once as out-edge lists over dense node indices.

| File under `relational/` | Holds |
|---|---|
| `graph.rs` | `Graph`: `tighten`, `relax`, `bounds_among` |
| `graph/layout.rs` | `Graph::of`: the endpoints numbered in key order, the edges bucketed by source |
| `graph/walk.rs` | `Walk`: the bounded relaxation and the buffers it keeps between walks |
| `graph/row.rs` | `Row`: one relaxation's answers by key |
| `rows.rs` | `StoreRows`: one store laid out once, each row walked at most once |

A round relaxes only the out-edges of the nodes the previous round improved. A
node that did not move offers the candidates it already offered, each applied or
beaten, so the ≤ k-edge answer and the `BudgetUse` verdict are those of scanning
every edge. A walk that used every round reports `Exhausted` only if one more
round would still improve a distance; a zero budget always does.

Several rows over one store share one `Graph`:

| Caller | How it shares |
|---|---|
| `summarize`, `close_over` | `Graph::bounds_among`: one walk per key, all on the same buffers; a key with no out-edge is not walked, since it reaches only itself |
| `pin_pairs` | tightens the store between its rows, so it mirrors each pinned edge with `Graph::tighten` instead of laying the store out again; a `lo` no edge leaves (`Graph::leads_out_of`) is not walked |
| `StoreRows::diff` | answers `query_diff` for any pair of one store; the class-invariant tiers ask an exit state about every candidate edge through it |
| `relax_from` | builds a `Graph` for its one row |

## The transfers

Kernel primitives. `soundness_tests.rs` checks each against every integer model of
a small store:

| Transfer | Effect |
|---|---|
| `tighten` / `tighten_all` | meet: keep the smaller bound. `tighten_all` is the batch form — a plain `set` loop lets a looser edge clobber a tighter one by arrival order |
| `forget_keys` | project out a reassigned / killed variable, in one pass over the store (`MapLattice::retain`); only ever loosens |
| `eliminate_key` | the *exact* single-variable projection: compose every `x → key → y` path into a direct `x → y` edge, then forget `key` |
| `shifted_edges` | the `x := x + c` transfer in unbounded integers, for a quantity that cannot wrap |
| `shifted_wrapping_edges` (`step.rs`) | the same transfer for a machine integer of a given `IntKind`: keeps only the edges still true of the wrapped sum, reading the no-wrap proof off the state |
| `lower_edges` | the half of a key's relations that survives an unquantified upward move |
| `scale_bound` | `t := b · k + c` for a `Scaling` over the target's `IntKind`: the transfer that can refuse for a premise it checks (`b ≥ 0`, the product inside the target's type), answering with a `ScaleOutcome` |
| `bound_mask`, `bound_quotient`, `bound_clamp` (`gated.rs`) | premise-gated transfers answering a `Gate`; each refuses, storing nothing, when the premise is unproven or the result key is its own operand |
| `floor_extremum` (`gated.rs`) | `t = a < b ? a : b` (or the maximum) is `≥ 0` once **both** arms are |
| `grown_edges` (`gated.rs`) | a grow `cap' = cap · k`: every `t ≤ cap` becomes `t < cap'`; `None` unless `cap ≥ 1` is proven |

| `checked_access_edges` (`access_fact.rs`) | the pair `κ0 - index <= 0`, `index - length <= -1` a guarded access leaves behind once it falls through |
| `loosest_guarantee` (`guarantee.rs`) | the bound every one of a family of sites guarantees — an empty family, or one unrelated site, guarantees nothing |
| `close_over` / `KeyClosure::close` | materialise every transitive difference among a key set as a direct edge (`Graph::bounds_among`, each result tightened into the store), so a relation survives the sparse syntactic merge. `KeyClosure` is the same closure repeated over the stores of one solve: it skips a store it already left unchanged. A store naming fewer than two of the keys is not laid out |
| `pin_pairs` / `meet_pinned` / `widen_pinned` | pin the proven `hi − lo ≤ 0` bounds of a rectangle as stored edges before a merge, meet states over the pins, and re-assert assumed edges after a widen |
| `summarize` / `rename` / `tighten_into` / `instantiate_into` / `intersect` | the interprocedural set (`summary.rs`): a callee's postcondition over its interface, instantiated at a call site, and the meet of several summaries |
| `Dbc::is_unsatisfiable` (`feasibility.rs`) | whether the store contradicts itself, which a must-analysis reads as "unreachable" |
| `TypeWindows` (`windows.rs`) | the integer window of each term: what the types alone imply, and the matching edges against κ0 |

**A result stored over its own operand** (`i = 2·i + 1`, `i = (i − 1) / 2`) would
relate the new value to the old under one key: a self-edge, a contradiction when
negative, which proves every bound.

- `CoincidentKeys::check` (`coincident.rs`) is that refusal, written once.
- `Gate::TargetIsOperand` and `ScaleOutcome::TargetIsOperand` are its two spellings.
- The CFG builder does not record a product whose target is its base.

`eliminate_key` is the Fourier–Motzkin / zone "project one clock" step. It
exists so a bound held only transitively through a rebound variable survives.
Forgetting that variable outright would lose the bound.

`checked_access_edges` is arithmetic only. The caller decides that a guard
exists and that neither key was rewritten.

Guard: `crates/2-sema/axle_sema_kernel/src/relational/soundness_tests.rs` (every
primitive), `gated.rs` tests (the refusals change nothing).

## Key interning

`KeyIntern` (`keys.rs`) is the term→key table. The sentinel is reserved at key
`0`, a hard capacity of `axle_common::limits::REL_MAX_KEYS` (`64`) is refused
conservatively (an unkeyable term is never related, so its accesses keep their
guard), and iteration is **deterministic** (mint order), so the key space cannot
vary run to run.

`axle_sema_passes` holds only the HIR→key *mapping* and *policy*; the graph algebra is
entirely kernel.

## The downward fixpoint drivers

Two kernel drivers run *downward*, for facts a least fixpoint from "nothing
proven" can never bootstrap — they are mutually inductive with no base case:

| Driver (kernel) | Guess-and-verify shape | Used by |
|---|---|---|
| `refine_greatest_fixpoint` / `refine_greatest_fixpoint_batch` (`crates/2-sema/axle_sema_kernel/src/dataflow/gfp.rs`) | refine a candidate set to its largest self-consistent subset | the class-invariant verify, the positivity tier |
| `assume_verify_loop_invariants` (`crates/2-sema/axle_sema_kernel/src/dataflow/loop_invariant.rs`) | assume at the header, verify at the back edge | the whole-program tier ([interprocedural.md](interprocedural.md)) |

## The Axle→kernel mapping

The kernel never learns what a key means. The Axle side turns HIR into keys in
these places, all under `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/`:

| Module | Owns |
|---|---|
| `relational/domain/terms.rs` | the vocabulary (`Term`, `Place`, `Rel`) and the `KeyMap` interning table |
| `relational/domain/decompose.rs` + `decompose/` | the *policy* that reads an HIR condition into difference constraints: `conditions.rs` (`&&` / `||` / `!`), `operands.rs` (`operand_affine`, `is_self`), `extremum.rs` (a stamped `min` / `max` call) |
| `relational/domain/field_classes.rs` | which class each name holds, for the kill of a field store |
| `relational/graph/seed.rs` | `seed_assign`, which turns `target = rhs` into the equality / modulo-upper / malloc-length edges it proves |

```text
Term = Zero | Local(LocalId) | Param(ParamId) | Len(Place) | Field(u32) | FieldLen(u32)
     | ContainerSize(Place) | PlaceField(Place,u32) | PlaceFieldLen(Place,u32)
Place = Local(LocalId) | Param(ParamId)
```

```axle
fn at(a: i32[], i: i64) -> i32 {
    if (i >= 0 && i < a.length) {   // κ0 - i <= 0   and   i - Len(a) <= -1
        return a[i];
    }
    return 0;
}
```

A `Term` maps an HIR shape onto an opaque key through `KeyMap`, capped at
`REL_MAX_KEYS`.

**`self` is a fact, not a position.** It is `SelfExpr`, or the parameter
`HirFunction::receiver_param` names. `is_self` reads that fact rather than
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

`ContainerSize(place)` is the logical `.size()`; `Len` is the physical length.

### What a store kills

`KeyMap::kill_keys` reads an `Overwrite`:

| `Overwrite` | Kills |
|---|---|
| `Binding(term)` | the term; for a `Local` / `Param`, also its `Len`, its `ContainerSize` and every field term rooted at it; for a field term, also that field's length term |
| `Field(slot)` | `Field(f)`, `FieldLen(f)`, `PlaceField(p, f)`, `PlaceFieldLen(p, f)` and `ContainerSize(p)`, for every `self` or place `p` whose class the store's class may share an object with |
| `AnyField` | every field term and every `ContainerSize` |

A field store is told apart by the field it fills, never by the name it is
spelled through, because two names may be one object:

- only the objects of a related class are hit (`domain::field_classes`);
- without a class table the kill reads the index alone, which only keeps more checks.
See [dataflow.md](dataflow.md#what-invalidates-a-relation).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Dense zone (DBM) over every pair of keys | Rejected: closing it is `O(V³)` per merge | Not planned; the sparse store and `close_over` cover the need |
| A term whose key would exceed the capacity | Refused conservatively, so the access keeps its guard | `KeyIntern` in `crates/2-sema/axle_sema_kernel/src/relational/keys.rs`, capped at `axle_common::limits::REL_MAX_KEYS` |
| Relations between machine-integer sums that can wrap | Only `shifted_wrapping_edges` (reads the no-wrap proof off the state) handles them; a wrapping sum without that proof is not stated | `crates/2-sema/axle_sema_kernel/src/relational/step.rs` |

## See also

- [`../../../overview/kernels/domains.md`](../../../overview/kernels/domains.md) — the kernel domains
- [dataflow.md](dataflow.md) — the CFG and forward transfer that reads from the domain
- [../relational.md](../relational.md) — routing index
