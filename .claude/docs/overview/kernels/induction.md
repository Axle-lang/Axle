# Induction algebra — what an index is worth on each iteration

`axle_sema_kernel::induction` (L0, R-09) is the arithmetic a loop consumer needs
to say which indices a group of accesses reaches over a nest, and when one check
before the nest stands for a guard on every access. It knows nothing about
loops, arrays or traps: keys are the caller's own opaque values.

| module | carries |
|---|---|
| `poly` | `Poly<K>` — a sparse integer polynomial over opaque keys, so two spellings of one invariant value compare equal. Checked `add` / `sub` / `scale` / `mul` / `shl`, capped in terms, degree and coefficient size. |
| `recurrence` | `Recurrence<K>` — `invariant + Σ stride_l · j_l`, the value an induction, a cursor or any index built from them by `+`, `−`, a literal factor or shift takes on iteration `j` of each level. Strides are literal: a product of two moving values has no form. |
| `span` | `covered_range` — the `(min, max)` a group reaches; `wrap_exact_limit` and `admit` — when a precheck over that span is exact in wrapping arithmetic, and the ceiling it must also hold; `span_width` — the narrowest `SpanWidth` the span stays exact in. |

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

The claim is tested exhaustively on four bits in `span`'s own tests. What it
needs of the consumer is one signed width for the whole index: a narrow value
extended into a wider sum is no longer its residue, and an unsigned wrap lands
inside the buffer instead of below it. `loop_bounds_hoist::groups` refuses both.

`admit` also holds the span's own arithmetic inside `i128`: at most `MAX_DEPTH`
levels, strides and windows below `2^32`, so the codegen transcription
([`codegen/lowering/loops.md`](../../codegen/lowering/loops.md)) never wraps. `span_width` then names the narrowest
width that is still exact — `Bits64` when `2^b + max(|lo|, |hi|) + Σ 2^(b+1)·|stride|
+ extent + 1` stays under `2^63` for operands of `b` bits, `Bits128` otherwise —
and the width travels as `axle_common::span_width::SpanWidth` on the precheck.

## Consumers

- `axle_hir_facts::loops::canon` builds the recurrences from HIR (the
  canonicaliser), keyed by places and loop-entry values.
- `axle_sema::hir_analyses::loop_bounds_hoist` groups them, admits each group
  through `span::admit`, and stamps `HirBoundsPrecheck`
  ([`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md)).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| An index whose stride is itself a moving value (a product of two recurrences) | Refused by design. The covered range would be a product of two unknowns, which neither `covered_range` nor `wrap_exact_limit` bounds. | A coverage argument for a product range, before `Recurrence::mul` accepts it. |
| Strides or windows past `STRIDE_BOUND` or `WINDOW_BOUND` | Refused with `SpanRefusal::Bound`. The `i128` headroom in `admit` depends on those bounds. | A new headroom argument in `span::admit`, before either bound is raised. |
