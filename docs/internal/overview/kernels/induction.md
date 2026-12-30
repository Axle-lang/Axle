# Induction algebra — what an index is worth on each iteration

`axle_sema_kernel::induction` (L0, R-09) is the arithmetic a loop consumer needs
to say which indices a group of accesses reaches over a nest, and when one check
before the nest stands for a guard on every access. It knows nothing about
loops, arrays or traps: keys are the caller's own opaque values.

**What it is.** Three modules: a polynomial algebra for loop-invariant values, an affine recurrence for values that move with the loop counters, and the span arithmetic that decides when one precheck is exact.

**Why it matters.** A precheck over a whole nest replaces a guard on every access, but only when the machine's wrapping arithmetic cannot make an access formed differently from its true value.

**How to read it.** Start with the table, then the wrap argument.

| Module | Carries | Kernel guarantees | Caller must guarantee | Consumers |
|---|---|---|---|---|
| `poly` (`Poly`, `Monomial`) | sparse integer polynomial over opaque keys; `add` / `sub` / `scale` / `mul` / `shl` | equal polynomials compute equal machine values at every width; every operation is checked and answers `None` past `COEFF_BOUND`, `MAX_TERMS` or `MAX_DEGREE` | a key denotes a value the loop does not write | `axle_sema_facts::loops::canon`, `axle_sema_passes::hir_analyses::loops::loop_bounds_hoist::groups` |
| `recurrence` (`Recurrence`, `LevelId`) | `invariant + Σ stride_l · j_l` with literal strides | `mul` refuses (`None`) two moving values, or a moving one times a non-constant invariant; opposite strides cancel | the counter `j_l` is the iteration number of the level it names | `axle_sema_facts::loops::canon` (builds the recurrences from HIR) |
| `span` (`wrap_exact_limit`, `admit`, `span_width`) | when one precheck over the reached span is exact in wrapping arithmetic, and the ceiling it must also hold | `admit` refuses a depth past `MAX_DEPTH`, a stride or window past `STRIDE_BOUND` / `WINDOW_BOUND`, or a width outside `2..=64`; `span_width` names the narrowest exact width | one signed width for the whole index; the precheck is taken before the nest and the accesses are the group's members | `axle_sema_passes::hir_analyses::loops::loop_bounds_hoist::groups` (`precheck`, `width_of`), `axle_sema_passes::hir_passes::loops::auto_vectorize::bounds` |

```
value of the index on each iteration (width b bits, L = 2^(b-1))

  ─┼───────────┼────────────────────┼──────────────┼─────────▶ value
  -L           0               min(len, L)        L
   │ trap      │◀── every formed index exact, in bounds ──▶│  trap
             a failing precheck: the first value outside [0, min(len, L))
             is one stride from an in-range one, so the original loop traps too
```

## The wrap argument

A machine index is its true value modulo `2^bits`, whichever intermediate sum
overflowed, because `+`, `−` and a literal `·` are ring operations. With
`L = 2^(bits−1)`:

- every true value in `[0, L)` is its own representative, so a precheck that
  also bounds the maximum by `L` makes every elided index the checked one;
- when the precheck fails, walk the iterations in order and take the first
  value outside `[0, min(len, L))`: its predecessor was inside, one stride
  (`|stride| ≤ L`) away, so it lies in `[−L, 0) ∪ [L, 2L) ∪ [len, L)` — a
  negative index or one past the length, a trap the guard would have raised.
  The first iteration has no predecessor; there `base ∈ [−L, L)` and a window
  of at most `L` give the same cases.

Guard: the tests of `crates/2-sema/axle_sema_kernel/src/induction/span.rs` check the claim exhaustively on four bits.

What it needs of the consumer is one signed width for the whole index. A narrow value extended into a wider sum is not its residue, and an unsigned wrap lands inside the buffer instead of below it.

`loop_bounds_hoist::groups` refuses both: a group whose nodes compute in mixed widths, or in an unsigned one, keeps its guards.

`admit` also holds the span's own arithmetic inside `i128`: at most `MAX_DEPTH` levels, strides and windows below `2^32`, so the codegen transcription ([`codegen/lowering/loops.md`](../../codegen/lowering/loops.md)) never wraps.

`span_width` then names the narrowest width that is still exact. It is `Bits64` when `2^b + max(|lo|, |hi|) + Σ 2^(b+1)·|stride| + extent + 1` stays under `2^63` for operands of `b` bits, and `Bits128` otherwise. The width travels as `axle_common::span_width::SpanWidth` on the precheck.

`admit` answers `Some(L)` as the ceiling only for a width below 64 bits; a 64-bit
index needs no ceiling, because a length is already at most `2^63 − 1`. An index
that is an exact integer (an induction, a place) has no width and no ceiling at all.

## Consumers

- `axle_sema_facts::loops::canon` builds the recurrences from HIR (the
  canonicaliser), keyed by places and loop-entry values, and reports the integer
  kinds the moving nodes compute in.
- `axle_sema_passes::hir_analyses::loops::loop_bounds_hoist` groups them, admits each group
  through `span::admit`, and stamps `HirBoundsPrecheck`
  ([`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md)).
- `axle_sema_passes::hir_passes::loops::auto_vectorize::bounds` builds the one precheck a
  vectorised loop needs, with `span_width` on its width.
- `axle_sema_kernel::vectorize` states each buffer access as a `Recurrence` over
  the induction, so "one lane per iteration at a literal offset" is a property of
  the algebra ([`vectorize.md`](vectorize.md)).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| An index whose stride is itself a moving value (a product of two recurrences) | Refused by design. The covered range would be a product of two unknowns, which `wrap_exact_limit` does not bound. | A coverage argument for a product range, before `Recurrence::mul` accepts it. |
| Strides or windows past `STRIDE_BOUND` or `WINDOW_BOUND` | Refused with `SpanRefusal::Bound`. The `i128` headroom in `admit` depends on those bounds. | A new headroom argument in `span::admit`, before either bound is raised. |

## See also

- [`../kernels.md`](../kernels.md) — the kernels overview
- [`domains.md`](domains.md) — the interval and relational domains a bounds analysis proves with
- [`dataflow.md`](dataflow.md) — the fixpoints a loop-carried fact is solved by
- [`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md) — the bounds analyses that consume the precheck
- [`../../codegen/lowering/loops.md`](../../codegen/lowering/loops.md) — the codegen transcription of the precheck
- `crates/2-sema/axle_sema_kernel/src/induction/` — `poly.rs`, `recurrence.rs`, `span.rs`
