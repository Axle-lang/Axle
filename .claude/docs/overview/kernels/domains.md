# Abstract domains — interval and relational lattices

`axle_sema_kernel::{interval, relational, bounds}` — the value and relation domains.

## `interval` — the integer interval lattice

The lattice a **range analysis** rides. An `Interval` is either `Empty` (⊥ — an
unreachable / contradictory state) or a `Range { lo, hi }` with `lo <= hi`.

Endpoints are `i128`, wide enough to hold every `i64` (and narrower) Axle value
with headroom, so `i128::MIN` / `i128::MAX` serve as the `∓∞` sentinels no real
value collides with. **All arithmetic saturates** to those sentinels rather than
wrapping — an abstract bound that overflows i128 is simply "unbounded on that
side", which is sound (a superset of the concrete set).

### Lattice operations

| Op | Meaning |
|---|---|
| `top()` / `empty()` / `constant(c)` / `range(lo, hi)` | ⊤ / ⊥ / singleton / normalised range |
| `le` | lattice order `⊑` (subset) |
| `join` (⊔) / `meet` (⊓) | smallest covering range / intersection |
| `widen` (▽) | termination: outward-moving endpoint jumps to ∓∞ |
| `widen_thresholds(new, ladder)` | precise widening: snap to tightest ladder threshold |

### Precise widening

Plain `widen` is correct but blunt: a loop counter's upper bound rockets to `+∞`
on the first outward step, losing every derived fact. The threshold ladder lets
the consumer name the landmarks a loop body re-establishes every iteration — `x =
y % C` keeps `x <= C-1`, so feeding `C-1` into the ladder stops the widening
there.

The result still ⊇ `old ⊔ new` (sound) and the finite ladder plus ∓∞ is climbed
monotonically (terminating). Choosing the ladder — reading the modulus / mask
constants off the loop body — is *consumer policy*; the kernel owns only the snap.

### Transfer functions

The monotone transfer functions map an HIR arithmetic node onto the domain:

| Transfer | Effect |
|---|---|
| `add` / `sub` / `neg` | range of endpoint products |
| `mul` | min/max of the four endpoint products |
| `and_mask(c)` | non-negative constant mask bounds result to `[0, mask]` |
| `rem_const(c)` | `[0, \|c\|-1]` for proven-non-negative dividend, signed remainder else |
| `shl_const(shift)` | = `× 2^shift` |

### Storage cells

A cell that starts as some value and is overwritten from several places holds,
at any read, one of those values — whatever order the writes run in, however
often, or whether they run at all. The kernel owns the join and the width
discipline; the consumer decides which cells have no other writer.

| Op | Meaning |
|---|---|
| `join_all(parts)` | ⊔ of a family; the empty family is ⊥ |
| `stored_in(window)` | what a cell of type `window` holds after the store: `self` when it fits, the whole window when it could wrap (⊥ is answered with the window too — a store that computed nothing is a gap, not unreachable code) |
| `cell_contents(initial, stores, window)` | the bound on any read: `initial` and every store, each confined to the window |

The window answer for an overflowing store is tighter than ⊤ and still a superset
of every wrapped result. `axle_sema`'s `range/sealed_tables` is the consumer: see
[`../../sema/analyses/value-range/range.md`](../../sema/analyses/value-range/range.md).

### Query predicates

| Query | Meaning |
|---|---|
| `is_nonneg` / `is_positive` | proven non-negative / positive |
| `excludes_zero` | proven non-zero divisor |
| `excludes_neg_one` | no `INT_MIN / -1` overflow |
| `fits_index(len)` | valid `[0, len)` index — bounds-check-elision fact |

The kernel owns the algebra and the convergence; `axle_sema` maps HIR
expressions onto it, picks the thresholds, and drives it to a fixpoint with
`dataflow`.

## `relational` — the difference-bound domain

The between-variables layer `interval` cannot express. `Dbc` is a sparse set of
constraints `hi − lo ≤ c` over opaque `u32` keys — the standard zone
half-encoding, stored as a `MapLattice<DiffKey, MaxBound>` so the canonical-⊤
discipline and the deterministic iteration come from the lattice rather than
from new code.

A **weaker** bound is **higher**, so a merge takes the max (only what both paths
prove survives) and a loosening bound widens straight to ⊤.

### Transitive closure: lazy computation

The transitive closure is deliberately **not** maintained — a dense zone costs
`O(V³)` per merge and densifies. Only the seeded edges are stored, and the
composed bound is computed lazily by a hop-capped Bellman–Ford:

| Query | Use | Complexity |
|---|---|---|
| `query_diff(src, dst)` | one pair | `O(V)` hops |
| `relax_from(row)` | whole row | `O(V²)` for all pairs from one key |
| `Graph::relax(row)` | whole row, store laid out once | per round, only the edges leaving what the last round improved |

The distinction is compile time, not precision — a `K × K` closure pair-by-pair
costs a factor `K` more. Each round reads the *previous* round's distances, so
after `k` rounds the answer is exactly the tightest bound over walks of ≤ `k`
edges; relaxing in place would make the result depend on how the caller numbered
its keys. A round that skips the nodes the previous round left unchanged gives
the same answer: those nodes offer nothing they did not already offer.

### Transfer functions

Zone transfers that move a state along a program:

| Transfer | Purpose |
|---|---|
| `tighten` | impose a new bound |
| `forget_keys` / `eliminate_key` | project away variables |
| `shifted_edges` / `lower_edges` | reindex variable pairs |
| `pin_pairs` / `scale_bound` | anchor or rescale relations |

Interprocedural trio: `summarize` / `rename` / `instantiate` — compose multiple
zones across call boundaries.

`KeyIntern` — the term → key table with a reserved sentinel, a hard cap and
deterministic iteration.

## `bounds` — access obligation, discharged from both stores

An indexed access poses one question — **is `0 ≤ index < bound`?** — and it is
stated here once rather than five times, in the vocabulary of each analysis that
asks it.

`Obligation` states it once (`0 ≤ base + shift + off < bound`) and `discharge`
answers it from the `interval` **and** `relational` stores together, over one
shared key space. Both halves reduce to a single primitive, `diff_ub(hi, lo)` —
the tightest bound on `hi − lo`, the *minimum* of what the two stores say — so a
term ceilinged by one and floored by the other is bounded here.

### Key SENTINEL_KEY

Key `SENTINEL_KEY` is the constant zero, so `Bound::Const(n)` needs no separate
machinery (`x − κ0` **is** `x`), and a three-term index — a fact the domain
cannot *store* — is still answered by splitting the sum through κ0.

### Vacuous reading rule

`false` means *unproven*, never *violated* — the caller keeps its check.
Unproven dominates every sum, so a tight bound on one addend can never cancel an
unknown on another.

An empty (⊥) interval on a key is read as **unproven**, not as unreachable. Read
literally, ⊥ says the query point is contradictory, so every bound naming the key
holds vacuously and the obligation discharges — one map entry unguarding that
access and every other access on the term. But ⊥ can be *arrived at* rather than
asserted: `Interval::range` normalises a crossed `lo > hi` to it, so a floor and
a ceiling computed independently and never cross-checked produce one by accident.
Since the elision it would buy applies only to code that never runs, the trade is
a silent unguarded write against nothing, and the store declines it.

### FactStore composability

`FactStore` is what *fills* the interval half. Several sources deposit what each
proved about a term (`meet_in`), the store **intersects**, and a floor from one
pass composes with a ceiling from another into a window neither concluded.

`is_nonneg` / `lower_of` / `upper_of` read the answer off the same `diff_ub`
against κ0 that the obligation's lower half already runs, so "non-negative" and
"the lower half discharged" cannot drift apart — they are the same call.

A crossed `Range { lo: 5, hi: 3 }` — the unnormalised spelling of ⊥ — becomes
`Interval::Empty` on the way in, so the store never holds a range that denotes no
value while answering as though it denoted one.

## `provenance` — the justification an engine computes

`Why` and `Proven<T>`: the reason an answer is what it is, reported beside it
instead of chosen by hand at the consumer.

| Proof | Meaning |
|---|---|
| `Interval(SourceTag)` | interval domain decided (with which source) |
| `Relational(hop_budget)` | relational domain decided (with walk depth) |
| `Composed` | both domains contributed |
| `Unbounded` | no fact, no budget helps |
| `HopBudgetExhausted` | walk stopped on budget; larger one may reach |
| `RefusedVacuous` | the store contradicts itself |

Those three collapse into one `false`, and into one `POS_INF`, in the numeric
API; they call for three different reactions.

`relational::query_diff_bound_traced` / `relax_from_traced` and
`bounds::nonneg_proof` are the traced entry points — the boolean and numeric
paths stay the hot ones and pay nothing for the extra answer.

## See also

- [`../kernels.md`](../kernels.md) — the L0 kernels overview
- [`dataflow.md`](dataflow.md) — the fixpoint engines these domains feed
- `crates/2-sema/axle_sema_kernel/src/interval/mod.rs` — interval implementation
- `crates/2-sema/axle_sema_kernel/src/relational/mod.rs` — relational implementation
- `crates/2-sema/axle_sema_kernel/src/bounds.rs` — access obligation
- `crates/2-sema/axle_sema_kernel/src/provenance.rs` — proof justification
