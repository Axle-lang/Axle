# Value-range analysis — bounds-check & div-guard elision

Two read-only guard-elision analyses that share one idea: a **runtime
safety guard is dead when sema can prove the fact it checks**. Both stamp
that proof on the HIR and let codegen drop the guard — *sema decides,
codegen transcribes* (CONV-001). Neither ever asks codegen to re-derive
anything; codegen reads a field and either emits the guard or does not.

A **guard** is the check the compiler emits in front of a runtime operation
that can fail: an array index that must stay inside the array, or a signed
division whose divisor must not be `0` or `-1`. A **stamp** is the field sema
writes on the HIR node to record its verdict. The guard is emitted unless the
stamp says `Elided`, so a pass that never runs leaves every guard in place.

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

### Which proof reaches which guard

Each tier proves a different fact, so each reaches a different set of guards:

| Tier | Proof | Reaches |
|---|---|---|
| `range` | the index value lies in an interval | an index bounded by a constant |
| `bounds_dom` | an identical guard already ran on this path | a repeated `a[i]` (for a compile-time-length receiver) |
| `bounds_redundancy` | a wider earlier guard on the same base covers this one | `a[i]` and `a[i + 1]` after a write to `a[i + 2]` |
| `relational` | a difference between variables | `i < n <= a.length` on a runtime length |
| `loop_bounds_hoist` | one precheck before the loop covers every iteration | an affine index in a counted loop |

---

## Scheduling

The bounds-elision tiers run in sequence, each pass only upgrading `Checked → Elided`.
The schedule table is `schedule.rs`; the
bounds-tier rows (`range`, `bounds_dom`, `bounds_redundancy`) are built in
`schedule_bounds.rs`. The part that matters here, with `…` for rows that do not
touch these guards:

```text
len_source ─► buf_count ─► field_len ─► index_signedness ─► scalar_signedness
           ─► div_guard ─► range ─► bounds_dom ─► bounds_redundancy
           ─► template_body ─► … ─► relational ─► … ─► positive_range
           ─► … ─► rtti_layout ─► field_inline ─► field_layout ─► …
           ─► loop_bounds_hoist
```

The edges that carry meaning:

- `field_len` runs right after `len_source` and `buf_count`. It turns a
  class field's header-read length into the constant its allocator gave it
  (see [lowering-stamps/bounds-and-length.md](lowering-stamps/bounds-and-length.md)),
  which lets `bounds_dom` key a guard on the constant rather than on the base.
- `div_guard` runs before `range` because `range` is what fills the intervals
  `positive_range` (`hir_analyses/arithmetic/positive_range.rs`, which requires
  `div_guard` and `range`) reads to recover the variable divisors `div_guard`
  refused.
- `loop_bounds_hoist` runs late in the schedule and requires `template_body`
  and `len_source`, so the length it hoists against is already stamped.

---

## Complement

- **`loop_bounds_hoist`** (`hir_analyses/loops/loop_bounds_hoist/`) — replaces a
  counted loop's **per-iteration** bounds guard with ONE preheader precheck,
  then elides the in-body guards. Covers both
  `for (i of L..n) { arr[i] }` and the counted `while`
  (`i = L; while (i < n) { …; i = i + step }`, the dominant stdlib shape).
  Where `range` proves an index in bounds at compile time, this pass proves
  it *loop-invariant*: a runtime bound `n` unrelated to `arr.length` cannot
  be folded away, but one check before the loop covers every `i < n`.

  The precheck (`HirBoundsPrecheck`, in
  `crates/0-base/axle_hir/src/stmt/bounds_precheck.rs`) traps unless, over the
  whole loop nest, the group's smallest index is `>= 0` and its largest index
  plus the access extent is `<= length` (and `<` the index limit when one is
  stamped). It reaches a **runtime-length `T[]`**
  whose index is affine in a counted loop's counters, a shape neither the
  lowering-time symbolic length bound, `bounds_redundancy` nor `relational`
  reaches.

  The hoist is sound only under conditions the pass checks before stamping:

  - the loop counter starts at a value `>= 0` and moves up by a positive literal
    step exactly once, as the loop's last act;
  - the bound is loop-invariant (a body that reassigns it re-guards;
    `loop_bounds_hoist/bound_invariance.rs` is the one-sided proof);
  - the body calls only pure builtins and stable callees — functions that
    re-point no array, free nothing, store through no pointer and always return
    (see [`effects.md`](effects.md));
  - the array is never reassigned, address-taken, shared, or declared in the body.

  > **Unverified:** the clause list above was not re-checked one by one against
  > `loops/loop_bounds_hoist/`; the module's `//!` soundness section is the
  > authority.

  The pass runs over the bodies `HirFunction::is_source_body` admits. A generic
  template is carried as its class's `generic_body`, and the loop-node precheck
  does not survive the per-instance clone, so hoisting the template would leave
  each instance elided with no trap. The concrete **instance** (a carried body
  with `is_template_body == false`) is hoisted instead, its precheck emitted
  straight to codegen. See the module doc's soundness section, and
  `loops/precheck.rs` for the shared preheader emission.

---

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `loop_bounds_hoist` refuses a loop whose body calls a callee that is not stable | by design: a callee that loops, throws, recurses, frees, re-points an array or stores through a pointer may move what the precheck read | [`effects.md`](effects.md), [`relational/limits.md`](relational/limits.md) |
| Hoist of a generic template body | by design: the template is skipped and its concrete instance is hoisted, because the precheck does not survive the per-instance clone | `loops/loop_bounds_hoist/run.rs` `run` |
| Clause-by-clause proof of the hoist preconditions | unverified against the module | `loops/loop_bounds_hoist/mod.rs` `//!` section |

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
