# Value-range analysis — bounds-check & div-guard elision

Two read-only guard-elision analyses that share one idea: a **runtime
safety guard is dead when sema can prove the fact it checks**. Both stamp
that proof on the HIR and let codegen drop the guard — *sema decides,
codegen transcribes* (CONV-001). Neither ever asks codegen to re-derive
anything; codegen reads a field and either emits the guard or does not.

> Every stamp on this page is optimisation-only — an un-run pass leaves
> every guard in place, which is correct, just unoptimised (see
> [soundness](value-range/range.md#soundness)).

---

## Pages

| Page | Covers |
|---|---|
| [`value-range/range.md`](value-range/range.md) | forward abstract interpreter over an integer-interval lattice; elides array bounds checks on provably-bounded indices; conditional return summaries; threshold widening for loop fixpoints |
| [`value-range/interval-domain.md`](value-range/interval-domain.md) | the kernel lattice, transfer functions, index fitness, divisor predicates |
| [`value-range/div-guard.md`](value-range/div-guard.md) | signed `div`/`mod` UB guard elision (literal divisors + interval-backed variable divisors via `positive_range`) |
| [`value-range/bounds-dom.md`](value-range/bounds-dom.md) | dominance-based identical-guard elision; proves the guard already ran, not what the value is |
| [`value-range/bounds-redundancy.md`](value-range/bounds-redundancy.md) | dominance + affine-coverage elision: an earlier, wider-offset guard on the same array base covers a narrower one (the stencil / sweep shape) |

---

## Scheduling

The bounds-elision tiers run in sequence, each pass only upgrading `Checked → Elided`:

```
field_len ──▶ index_signedness ──▶ scalar_signedness ──▶ div_guard ──▶ range ──▶ bounds_dom
      ▲                                                                    │
      │                                                                    ▼
      │                                              loop_bounds_hoist ◀── bounds_redundancy
      │                                                    ▲
      └────────────────────────────────────────────────────┘
                         (late stage, see lowering-stamps.md)

positive_range (interprocedural) ──▶ follows relational tier
```

`field_len` heads the chain because it supplies a length the two eliders behind
it need a *number* for: it folds a class field's element count into the access
(see [lowering-stamps/bounds-and-length.md](lowering-stamps/bounds-and-length.md)),
which is what lets `bounds_dom` key a signature on the constant rather than on
the base.

`div_guard` runs before `range` because `range` is what fills the intervals
`positive_range` (`hir_analyses/arithmetic/positive_range.rs`) then reads to recover the
variable divisors `div_guard` refused.

---

## Complement

- **`loop_bounds_hoist`** (`hir_analyses/loops/loop_bounds_hoist/`) — replaces a
  counted loop's **per-iteration** bounds guard with ONE preheader precheck
  `n <= arr.length`, then elides the in-body guards. Covers both
  `for (i of L..n) { arr[i] }` and the counted `while`
  (`i = L; while (i < n) { …; i = i + step }`, the dominant stdlib shape).
  Where `range` proves an index in bounds at compile time, this pass proves
  it *loop-invariant*: a runtime bound `n` unrelated to `arr.length` cannot
  be folded away, but `n <= length` checked once covers every `i < n`. It
  reaches a **runtime-length `T[]`** whose index is affine in a counted loop's
  counters, by hoisting one preheader precheck — a shape neither the
  lowering-time symbolic length bound, `bounds_redundancy` nor `relational`
  reaches. Sound only when: `i >= 0` (literal-`>= 0` init/range start) and `i`
  moves up by a positive-literal step exactly once as the loop's last act;
  the bound is loop-invariant (a body that reassigns it re-guards); the body
  is call-free (pure builtins exempt); and the array is never reassigned /
  address-taken / shared / body-declared. Runs **after** `template_body` and
  covers the bodies `HirFunction::is_source_body` admits: a generic template is
  carried as its class's `generic_body` and the loop-node precheck does not
  survive the per-instance clone, so hoisting the template would leave each
  instance elided-with-no-trap; the concrete **instance** (a carried body with
  `is_template_body == false`) is hoisted here instead, its precheck emitted
  straight to codegen. See the module
  doc's soundness section, and `loops/precheck.rs` for the shared preheader
  emission.

---

## See also

- [`relational.md`](relational.md) — the **relational** bounds engine that
  runs *after* these passes and closes what they cannot: cross-variable
  chains (`i < n <= a.length`), variable AND-masks, and container class
  invariants (`keys[h & self.mask]`). Where `range` bounds against a
  constant, it reasons between variables.
- [`lowering-stamps.md`](lowering-stamps.md) — the sibling per-node
  stamps (`index_signedness` feeds the same GEP path; `scalar_signedness`
  the same wrap-aware signedness discipline)
- [`../../overview/crate-layout.md`](../../overview/crate-layout.md) — the
  L0 `axle_sema_kernel` (interval lattice + dataflow engines) and R-09
- [`shape.md`](shape.md) · [`effects.md`](effects.md) — the other analyses
- `crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs` — the `Elided`
  consumer (bounds-check emission)
