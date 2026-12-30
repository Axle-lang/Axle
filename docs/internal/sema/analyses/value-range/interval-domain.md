# The abstract domain — kernel interval lattice

**What.** The integer interval lattice `axle_interval::Interval`, the value domain of the range analysis.

**Why.** Every bounds, divisor and overflow proof on a single value is stated in it.

**How to read it.** The two forms, the lattice operations, the transfers, the predicates, the limits.

The domain is `axle_interval::Interval`
(`crates/0-base/axle_interval/src/lattice/interval.rs`) — pure, language-agnostic L0
mechanism (R-09; `axle_interval` owns the algebra, `axle_sema_kernel` the
convergence, and neither names an Axle type). See [`../../../overview/crate-layout.md`](../../../overview/crate-layout.md)
for the kernel's place in the layering.

```
Interval ::= Empty            (⊥ — no concrete value: unreachable / contradiction)
           | Range { lo, hi } (lo ≤ hi, endpoints i128; NEG_INF / POS_INF = ∓∞)
```

`top()` = `[−∞, +∞]` (⊤, every integer). Endpoints are `i128`, wide
enough to hold every `i64` and `u64` Axle value with headroom, so
`i128::MIN` / `i128::MAX` are the `∓∞` sentinels no real value collides
with. Every arithmetic transfer **saturates** to those sentinels rather
than wrapping — an abstract bound that overflows i128 is simply
"unbounded on that side", which is sound (a superset of the concrete
set).

## Lattice operations

| Operation | Meaning |
|---|---|
| `join` (⊔) | smallest range covering both (control-flow merge) |
| `meet` (⊓) | intersection, ⊥ if disjoint (constraint refinement) |
| `le` (⊑) | subset order; ⊥ ⊑ everything |
| `widen` / `widen_thresholds` | loop-fixpoint termination guarantee (see [range.md](range.md#fixpoint-with-threshold-widening)) |

```text
  join([0,0], [1,1])    = [0, 1]         smallest range covering both
  meet([0,3], [5,9])    = ⊥              disjoint: no value survives
  [0,0] ▽ [0,1]         = [0, +∞]        hi moved outward, pushed to +∞
```

## Transfer functions

Monotone integer operations on intervals:

| Transfer | Meaning |
|---|---|
| `add` / `sub` / `mul` / `neg` | min/max of endpoint combinations, saturating (`transfer/arithmetic.rs`) |
| `rem_by(divisor)` | `x % d` for an interval divisor |
| `and_mask(mask)` | `x & maskLit` with `mask >= 0` is `[0, mask]` (every set bit is within the mask). This is exactly what a power-of-two-sized hash table's `slot = h & (cap-1)` relies on: `h & (cap-1) ∈ [0, cap-1] ⊂ [0, cap)`. |
| `rem_const(c)` | `x % c` for constant non-zero `c`: `[0, \|c\|-1]` when the dividend is proven non-negative, else the symmetric signed remainder `[-(\|c\|-1), \|c\|-1]`. |

## Index fitness

`Interval::fits_index(len)` = every value is in `[0, len)` (`lo >= 0 &&
hi < len`). ⊥ vacuously fits: unreachable code proves anything, so the answer for ⊥
carries no information about the program.

## Divisor predicates

The lattice answers the divisor question with `excludes_zero`,
`excludes_neg_one` and `is_positive`. `is_positive` reads ⊥ as vacuously
true, so a caller that needs a real proof goes through the `nonneg_facts`
reader, which refuses ⊥ and crossed ranges (see [div-guard.md](div-guard.md)).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Relations between two variables, or to a runtime array length | Not expressible: an interval holds constants only | The difference-bound domain in [`../relational.md`](../relational.md) |
| Bit-level facts (known bits, alignment) | Not modelled: `and_mask` bounds the result only for a non-negative constant mask, and a negative mask gives ⊤ | No known-bits lattice exists; a new kernel domain would be needed |
| Float values | No float interval: a float division carries no guard (IEEE-754), so nothing asks for one | A float lattice in `axle_sema_kernel`, should a float fact ever be worth proving |

## See also

- [range.md](range.md) — the forward abstract interpreter that populates intervals
- [div-guard.md](div-guard.md) — signed div/mod guard elision using divisor predicates
- [bounds-dom.md](bounds-dom.md) — identical-guard elision, the tier that needs no interval
- [../value-range.md](../value-range.md) — parent index
