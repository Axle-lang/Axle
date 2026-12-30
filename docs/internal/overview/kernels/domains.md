# Abstract domains — interval and relational lattices

`axle_interval` and `axle_sema_kernel::{relational, bounds}` — the value and relation domains.

**What it is.** The abstract values a range or relation analysis computes with.

**Why it matters.** An abstract value that is too wide proves nothing, and one that is too narrow is
unsound, so each domain states exactly which of its operations are sound.

**How to use it.** Pick the domain that can express your fact: `interval` for one value's range,
`relational` for the difference between two values, `bounds` to ask whether an
access is in range, `provenance` to report why an answer is what it is.

| Domain | Value | Kernel guarantees | Caller must guarantee | Consumers |
|---|---|---|---|---|
| `interval` | `Interval` (`Empty` or `[lo, hi]`, `i128`) | every operation over-approximates the concrete set; arithmetic saturates to ∓∞; `fit_in` never tightens to a wrapped window | the transfer chosen matches the HIR operator; the widening ladder names landmarks the body re-establishes | `hir_analyses::bounds::range` (`driver`, `place::maybe_elide`), `range::sealed_tables::declared`, `arithmetic::positive_range` |
| `relational` | `Dbc`, difference constraints `hi − lo ≤ c` over `u32` keys | canonical zone (absent = ⊤); a hop-capped closure that never over-claims; `query_diff_bound` reports `Infeasible` for the witnesses it can see | terms are interned through `KeyIntern` (sentinel κ0 at key 0); the hop budget is the caller's | `hir_analyses::bounds::relational` (`dataflow::flow`, `graph::extract`, `invariant`, `container`) |
| `bounds` | `Obligation` (`0 ≤ index < bound`) and `Verdict` | `false` means unproven, never violated; ⊥ proves nothing in either store; each half is the minimum of the two stores | both stores share one key space; the caller keeps the check when `discharge` is `false` | `hir_analyses::shared::nonneg_facts` (`FactStore`, `is_nonneg`, `lower_of`, `discharge`) |
| `provenance` | `Why`, `Proven<T>` | a refusal names its cause (`HopBudgetExhausted`, `RefusedVacuous`, `Unbounded`) | the traced entry points are used only where the reason is read | `shared::nonneg_facts` tags its deposits with `SourceTag`; no pass reads a traced answer |

```
Obligation { index = base + shift + off, bound }      0 ≤ index < bound
        │
        ├─ lower half ──▶ diff_ub(κ0, index) ≤ 0     ─┐
        └─ upper half ──▶ diff_ub(index, bound) ≤ −1 ─┤
                              │                      │
   diff_ub(hi, lo) = min( interval_hi(hi) − interval_lo(lo),  query_diff(hi, lo) )
                                                       │
                              Verdict { lower, upper } ─▶ proven = both
                                                       │
                       the caller elides its check only when proven
```

## `interval` — the integer interval lattice

The crate `axle_interval`: the program model stores an interval on a node, so
the algebra sits below the engines that solve over it.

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
| `top()` / `empty()` / `constant(c)` / `range(lo, hi)` | ⊤ / ⊥ / singleton / normalised range (a crossed `lo > hi` becomes ⊥) |
| `le` | lattice order `⊑` (subset) |
| `join` (⊔) / `meet` (⊓) | smallest covering range / intersection |
| `widen` (▽) | termination: outward-moving endpoint jumps to ∓∞ |
| `widen_thresholds(new, ladder)` | precise widening: snap to tightest ladder threshold |
| `fit_in(kind)` | `self` when it wholly fits the window of `kind`, ⊤ otherwise (never a wrapped, tighter bound) |

### Integer conversion

`converted(IntConversion { from, to, out_of_range })` is the one door for an
integer cast. The machine's conversion is "the value modulo `2^bits`, read in
the target window" for a widening, a truncation and a same-width reinterpret
alike, so the door keys on the two `IntKind`s and never on the cast's name.

| Case | Answer |
|---|---|
| operand (reduced into the `from` window by `as_value_of`) fits `to` | unchanged — `[0, 15]` from `u32` to `i32` stays `[0, 15]` |
| `OutOfRange::Traps` | the meet with the `to` window: a value it cannot hold never gets past the trap |
| `OutOfRange::Wraps`, operand inside one lap of `2^bits` | the exact wrapped image — `[-3, -1]` `i8` → `u8` is `[253, 255]` |
| `OutOfRange::Wraps` otherwise | the whole `to` window: sound, and tighter than ⊤ |

A signed operand reaching below zero converted to an unsigned kind never fits:
the sign extension sends `-1` to the top of the window, so keeping the operand's
interval would be unsound. ⊥ stays ⊥.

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
| `add` / `sub` / `neg` | range of endpoint sums and differences, saturating |
| `mul` | min/max of the four endpoint products |
| `and_mask(c)` | non-negative constant mask bounds result to `[0, mask]` |
| `rem_const(c)` | `[0, \|c\|-1]` for proven-non-negative dividend, signed remainder else |
| `shl_const(shift)` | `× 2^shift` |

The bitwise and division transfers also take intervals for their operands; the
constant forms are projections of those.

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
| `stored_contents(stores, window)` | the same for a cell no value occupies until a store writes it: the stores alone, each confined; ⊥ when there are none |

The window answer for an overflowing store is tighter than ⊤ and still a superset
of every wrapped result. `axle_sema`'s `range/sealed_tables` is the consumer: see
[`../../sema/analyses/value-range/range.md`](../../sema/analyses/value-range/range.md).

### Trip ceiling

`trip_ceiling(lo, hi, inclusion)` (a `RangeInclusion`) is the most iterations
`for v of lo..hi` (or `lo..=hi`) can run, from the intervals of its two ends:
`hi`'s ceiling minus `lo`'s floor, plus one when inclusive, never below zero.

It answers `None` — a refusal, not a guess — when an end is ⊥, `lo` has no
floor, `hi` has no ceiling, or the arithmetic leaves `i128`. The end that does
not grow the count (`lo`'s ceiling, `hi`'s floor) may be open. `axle_sema`
evaluates the two ends and owns the walk; the arithmetic is the kernel's.

### Query predicates

| Query | Meaning |
|---|---|
| `is_nonneg` / `is_positive` | proven non-negative / positive |
| `excludes_zero` | proven non-zero divisor |
| `excludes_neg_one` | no `INT_MIN / -1` overflow |
| `fits_index(len)` | valid `[0, len)` index — bounds-check-elision fact |

Each predicate answering `true` holds of every concrete member of the interval;
a consumer that drops a runtime guard on one of them relies on exactly that.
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
| `query_diff(hi, lo, max_hops)` | one pair | `O(max_hops · E)` over the seeded edges |
| `relax_from(dbc, lo, max_hops)` | whole row from one subtrahend | one relaxation, `O(max_hops · E)` in the worst case |
| `Graph::relax(lo, max_hops)` | whole row, store laid out once | per round, only the edges leaving what the last round improved |
| `Graph::bounds_among(keys, max_hops)` | every bound between two of `keys` | one walk per key that has an out-edge, on shared buffers |
| `StoreRows::diff(hi, lo)` | any number of pairs of one unchanged store | one layout, one walk per distinct `lo` |

The distinction is compile time, not precision — a `K × K` closure pair-by-pair
costs a factor `K` more. Each round reads the *previous* round's distances, so
after `k` rounds the answer is exactly the tightest bound over walks of ≤ `k`
edges; relaxing in place would make the result depend on how the caller numbered
its keys.

A round that skips the nodes the previous round left unchanged gives the same
answer: those nodes offer nothing they did not already offer.

`query_diff_bound` is the proof form of the same query: a store that is
contradictory from the row's source — a ⊥ edge composed into the walk, or a
negative cycle through the source — reports `Infeasible` instead of the number it
implies.

### Transfer functions

Zone transfers that move a state along a program:

| Transfer | Purpose |
|---|---|
| `tighten` | impose a new bound |
| `forget_keys` / `eliminate_key` | project away variables |
| `shifted_edges` / `lower_edges` | reindex variable pairs |
| `pin_pairs` / `scale_bound` | anchor or rescale relations |

Interprocedural: `summarize` and `rename` give a callee's relations over its
formals and move them to a call site's actuals. `instantiate_into` is the one
call a caller makes per call site, applying the renamed summary to the caller's
zone through `tighten_into`. Together they compose zones across call boundaries.

`KeyIntern` — the term → key table with a reserved sentinel, a hard cap and
deterministic iteration. A term minted past the cap is refused as `None`, and the
caller leaves that term unrelated, so its checks stay in.

`TypeWindows` — the constant range each term's machine type confines it to.

The caller notes one window per term (two notes meet), and the table answers the
window edges `t − κ0 ≤ hi` / `κ0 − t ≤ −lo` to re-assert at every node, plus
`implies(hi, lo, c)` for a relation the windows alone prove (`#[must_use]`; a
missing, infinite or contradicted window refuses).

The ceilings are what let `shifted_wrapping_edges` keep a self-step's floor,
since the relations alone never bound a term by a constant.

**Premise-gated transfers** — the bound a recognised shape proves only once the
state proves its premise. Each stores its edges or refuses and stores nothing,
answering a `#[must_use]` `Gate` (`Applied`, `PremiseUnproven`, `OffsetOverflow`,
`TargetIsOperand`).

A transfer whose result is stored over one of its own operands refuses with
`TargetIsOperand` (`ScaleOutcome::TargetIsOperand` for `scale_bound`): its edges
would relate a key to itself, and a negative self-edge is a contradiction that
proves everything. `relational::coincident` holds that check once.

| Engine | Shape | Edge | Premise |
|---|---|---|---|
| `bound_mask` | `slot = x & m` | `0 ≤ slot ≤ m` | `m ≥ 0` |
| `bound_quotient` | `t = (b + o) / k` | `0 ≤ t ≤ b + o` | `b + o ≥ 0` |
| `floor_extremum` | `t = min/max(a, b)` | `t ≥ 0` | both arms `≥ 0` |
| `bound_clamp` | `max(min(v, X), B)` / mirror (`Clamp`, `Extremum`) | `t ≤ X` / `t ≥ X` | `B ≤ X` / `X ≤ B` |
| `scale_bound` | `t = b · k + c` | `t ≥ b + c ≥ 0` | `b ≥ 0` and a constant ceiling on `b` (`ScaleOutcome`) |
| `grown_edges` (read-only) | `cap' = cap · k`, `k ≥ 2` | every `t ≤ cap` becomes `t < cap'` | `cap ≥ 1`; `None` otherwise |

Which assignment is which shape is the caller's recognition.

## `bounds` — access obligation, discharged from both stores

An indexed access poses one question — **is `0 ≤ index < bound`?** — and it is
stated here **once**, for every analysis that asks it.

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
literally, ⊥ says the query point is contradictory, so every bound naming the
key holds vacuously and the obligation discharges — one map entry unguarding
that access and every other access on the term.

But ⊥ can be *arrived at* rather than asserted: `Interval::range` normalises a
crossed `lo > hi` to it, so a floor and a ceiling computed independently and
never cross-checked produce one by accident.

Since the elision it would buy applies only to code that never runs, the trade
is a silent unguarded write against nothing, and the store declines it. A
difference store that is contradictory is read the same way.

### FactStore composability

`FactStore` is what *fills* the interval half. Several sources deposit what each
proved about a term (`meet_in`), the store **intersects**, and a floor from one
pass composes with a ceiling from another into a window neither concluded.

`is_nonneg` / `lower_of` / `upper_of` read the answer off the same `diff_ub`
against κ0 that the obligation's lower half already runs, so "non-negative" and
"the lower half discharged" cannot drift apart — they are the same call.

What that call costs follows the relations in the store:

| The difference store | What the question reads |
|---|---|
| relates some terms | the deposits restated as edges, then the bounded walk |
| relates nothing | the term's own interval; no graph is laid out |

The second row is every question about one term alone, which is most of them.

A crossed `Range { lo: 5, hi: 3 }` — the unnormalised spelling of ⊥ — becomes
`Interval::Empty` on the way in, so the store never holds a range that denotes no
value while answering as though it denoted one.

## `provenance` — the justification an engine computes

`Why` and `Proven<T>`: the reason an answer is what it is, reported beside it
instead of chosen by hand at the consumer.

| Proof | Payload | Meaning |
|---|---|---|
| `Why::Interval` | `key`, `source: Option<SourceTag>` | interval domain decided, with the deposit that last tightened the key |
| `Why::Relational` | `hops` | relational domain decided, at this walk depth |
| `Why::Composed` | none | both domains contributed |
| `Why::Unbounded` | `hi`, `lo` | no fact, no budget helps |
| `Why::HopBudgetExhausted` | `hi`, `lo`, `budget` | walk stopped on budget; a larger one may reach |
| `Why::RefusedVacuous` | `key` | the store contradicts itself |

Those three refusals collapse into one `false`, and into one `POS_INF`, in the
numeric API; they call for three different reactions.

`relational::query_diff_bound_traced` / `relax_from_traced` and
`bounds::nonneg_proof` are the traced entry points — the boolean and numeric
paths stay the hot ones and pay nothing for the extra answer.

## Guards

Guard: `crates/0-base/axle_interval/src/tests/` (the interval laws and soundness) and the tests beside `relational`, `bounds` and `provenance` in `axle_sema_kernel`.

## See also

- [`../kernels.md`](../kernels.md) — the kernels overview
- [`dataflow.md`](dataflow.md) — the fixpoint engines these domains feed
- [`graph.md`](graph.md) — the graph a relational or interval fact is read at
- [`induction.md`](induction.md) — the index algebra that proves a whole loop's accesses in one precheck
- [`../../sema/analyses/value-range/interval-domain.md`](../../sema/analyses/value-range/interval-domain.md) — the interval lattice as sema reads it
- [`../../sema/analyses/relational/domain.md`](../../sema/analyses/relational/domain.md) — the difference-bound domain as sema reads it
- `crates/0-base/axle_interval/src/lattice/interval.rs` — interval implementation
- `crates/2-sema/axle_sema_kernel/src/relational/mod.rs` — relational implementation
- `crates/2-sema/axle_sema_kernel/src/bounds.rs` — access obligation
- `crates/2-sema/axle_sema_kernel/src/provenance.rs` — proof justification

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `relational::{instantiate_into, tighten_into, pin_pairs}`, `bounds::{nonneg_proof, upper_of}` | Built and tested; no reader in `axle_sema` or `axle_codegen`. | An interprocedural bounds analysis (the first pair), a store that anchors transitive bounds (`pin_pairs`), a consumer wanting a traced non-negativity or numeric upper bound (the last two). |
| `Interval::excludes_neg_one` | Built and tested; no compiler reader. | A consumer that drops the signed `MIN / -1` guard from an interval proof. |
| Negative cycles not routed through the query's source | Not detected. `query_diff_bound` reports `Infeasible` only from the two witnesses a single row can see, so a store that is unsatisfiable elsewhere can still yield a finite bound. | A whole-store feasibility check at the discharge site, `O(V · E)` per query; not built. |
