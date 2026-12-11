# axle_interval — the integer interval domain

The abstract value a range analysis computes and the program model stores: a
bounded integer interval `[lo, hi]` with ∓∞ endpoints, its lattice, and the
transfer functions of integer arithmetic over it. Pure algebra: nothing here
names an Axle type, a node or a pass (rule **R-09**).

| | |
|---|---|
| **Layer** | L0 — kernel |
| **Depends on** | `axle_common`, for `IntKind` alone: a width and a signedness, no language |
| **Depended on by** | [`axle_sema_kernel`](../../2-sema/axle_sema_kernel/) (the range and relational engines solve over it), [`axle_hir_core`](../axle_hir_core/) (the proven range a node stores), [`axle_hir`](../axle_hir/), [`axle_sema_facts`](../../2-sema/axle_sema_facts/), [`axle_sema_lowering`](../../2-sema/axle_sema_lowering/), [`axle_sema_passes`](../../2-sema/axle_sema_passes/), [`axle_codegen_lowering`](../../3-codegen/axle_codegen_lowering/) (reads the stored range), and the out-of-workspace [`axle_fuzz_kernel`](../../7-dev/axle_fuzz_kernel/README.md) |
| **`unsafe`** | `#![forbid(unsafe_code)]` — none |
| **Gates** | `tools/watchdogs/check_l0_purity.sh` (R-09), `tools/watchdogs/check_layers.sh` (it names no engine) |
| **Design pages** | [`kernels/domains.md`](/docs/internal/overview/kernels/domains.md), [`value-range/interval-domain.md`](/docs/internal/sema/analyses/value-range/interval-domain.md), [`value-range/arith-fit.md`](/docs/internal/sema/analyses/value-range/arith-fit.md) |

## Why a crate of its own

The domain has two kinds of reader, and only one of them runs an analysis.

- The fixpoint engines of `axle_sema_kernel` drive it to convergence.
- The HIR stores an interval on a node, as the proof a later reader transcribes.

A stored value must not bring a pass scheduler with it, so the algebra sits
below both. `axle_sema_kernel` implements its `Lattice` trait for `Interval`,
where the trait lives.

## `Interval`

`Interval` is `Empty` (⊥) or `Range { lo, hi }` over `i128`, wide enough to hold
both `u64::MAX` and `i64::MIN`; `NEG_INF` / `POS_INF` (`i128::MIN` / `i128::MAX`)
are the ∓∞ sentinels. All arithmetic **saturates** to the sentinels rather than
wrapping: an abstract bound that overflows is "unbounded on that side", which is
sound.

| Group | Members |
|---|---|
| construction | `top`, `empty`, `constant`, `range` (normalises a crossed range to ⊥), `nonneg_upto`, `of_kind` / `fit_in` (width and signedness through `IntKind`) |
| lattice | `le`, `join`, `meet`, `widen`, `widen_thresholds`, `narrow` |
| branch refinement | `narrow_lt`, `narrow_le`, `narrow_gt`, `narrow_ge`, `narrow_eq`, `narrow_ne` |
| arithmetic | `add`, `sub`, `neg`, `mul`, `div`, `rem_const`, `rem_by` |
| bitwise | `bitand`, `and_mask`, `bitor`, `bitor_mask`, `bitxor`, `shl_by`, `shl_const`, `shr_by`, `shr`, `ushr_by` |
| queries | `is_nonneg`, `is_positive`, `excludes_zero`, `excludes_neg_one`, `fits_index` |

The bitwise transfers take intervals for the mask and the shift count too; the
constant forms are projections of those, so a bound has one definition whatever
the operand's spelling.

## Modules

| Module | Holds |
|---|---|
| [`lattice`](src/lattice.rs) | `Interval`, `NEG_INF` / `POS_INF`, the constructors, the predicates, `le` / `join` / `meet` / widening |
| [`endpoint`](src/endpoint.rs) | arithmetic on one endpoint: saturating, with ∓∞ absorbing (`sat_add`, `sat_sub`) |
| [`transfers`](src/transfers.rs) | narrowing, branch refinement and the arithmetic transfers |
| [`bitwise`](src/bitwise.rs) | the mask and shift transfers |
| [`convert`](src/convert.rs) | integer-to-integer conversion (`IntConversion`, `OutOfRange`) |
| [`cell`](src/cell.rs) | what a storage cell written from several places holds (`join_all`, `stored_in`) |
| [`trip`](src/trip.rs) | the iteration ceiling of a counted range (`trip_ceiling`, `RangeInclusion`) |
| [`arith_fit`](src/arith_fit.rs) | the window obligation: `Window`, `ArithObligation`, `ValueObligation`, `arith_verdict`, `value_verdict` → `FitVerdict` |

Everything but `arith_fit` is published at the crate root.

## `arith_fit` — does the result stay in its window?

An integer operation is exact only while its mathematical result fits the
result type. `arith_verdict` answers that for `+ − × neg` from the operand
intervals, `value_verdict` for a value entering a window.

- **Sound, not complete.** `FitVerdict::Unproven` means *keep the runtime check*.
- **⊥ proves nothing.** An empty operand is answered `Unproven`.

## Testing

Unit tests sit beside each module. Two suites cover the whole domain:

- [`src/tests.rs`](src/tests.rs) — worked examples of every transfer.
- [`src/soundness_tests.rs`](src/soundness_tests.rs) — brute force: every
  transfer's result contains every concrete result over an endpoint ladder that
  includes both sentinels, plus the lattice laws, monotonicity and the
  termination of the widening and narrowing chains.

```bash
cargo test -p axle_interval
```
