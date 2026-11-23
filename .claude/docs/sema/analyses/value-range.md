# Value-range analysis — bounds-check & div-guard elision

**This page covers** the family of guard-elision analyses that run before the
relational pass: what each tier proves, the order they run in, and the loop
precheck tier (`loop_bounds_hoist`) that complements them. The mechanism of each
analysis lives in the sub-pages listed under [Pages](#pages).

A **guard** is the check the compiler emits in front of a runtime operation that
can fail: an array index that must stay inside the array, or a signed division
whose divisor must not be `0` or `-1`. A **stamp** is the field sema writes on
the HIR node to record its verdict. The guard is emitted unless the stamp says
`Elided`.

Every analysis here shares one idea: **a runtime safety guard is dead when sema
can prove the fact it checks**. Each stamps that proof on the HIR and lets codegen
drop the guard — *sema decides, codegen transcribes* (CONV-001). Codegen never
re-derives anything: it reads a field and either emits the guard or does not.

> Every stamp on this page is optimisation-only — a pass that never runs, or
> cannot prove its case, leaves the guard in place, which is correct, just
> unoptimised (see [soundness](value-range/range.md#soundness)).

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
| `bounds_dom` | an identical guard already ran on this path | a repeated `a[i]` (for a compile-time-length receiver, a row of same-capacity buffers) |
| `bounds_redundancy` | a wider earlier guard on the same base covers this one | `a[i]` and `a[i + 1]` after a write to `a[i + 2]` |
| `relational` | a difference between variables | `i < n <= a.length` on a runtime length |
| `loop_bounds_hoist` | one precheck before the loop covers every iteration | an affine index in a counted loop |

---

## Scheduling

The bounds-elision tiers run in sequence, each pass only upgrading
`Checked → Elided`, and the stamp records which tier did it first
(`Stamped<BoundsCheckPolicy>`, [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md)). The schedule table is
`crates/2-sema/axle_sema/src/hir_analyses/schedule.rs`; the bounds-tier rows
(`range`, `bounds_dom`, `bounds_redundancy`) are built in `schedule_bounds.rs`.
The part that matters here, with `…` for rows that do not touch these guards:

```text
len_source ─► field_len ─► index_signedness ─► scalar_signedness
           ─► div_guard ─► range ─► bounds_dom ─► bounds_redundancy
           ─► template_body ─► realloc_idiom ─► relational ─► … ─► positive_range
           ─► … ─► loop_bounds_hoist
```

| Row | Requires | Why the order |
|---|---|---|
| `field_len` (optional) | — | runs right after `len_source`; turns a class field's header-read length into the constant its allocator gave it (see [lowering-stamps/bounds-and-length.md](lowering-stamps/bounds-and-length.md)), which lets `bounds_dom` key a guard on the constant rather than on the base |
| `range` | `len_source` | reads the length source stamped on each access |
| `bounds_dom` | `range`, `len_source` | reads `range`'s stamps and the stamped length source |
| `bounds_redundancy` | `range`, `index_signedness` | reads `range`'s stamps and the lower-bound witness `relational::proven_nonneg_locals` |
| `positive_range` | `div_guard`, `range` | `div_guard` runs before `range` because `range` is what fills the intervals `positive_range` (`crates/2-sema/axle_sema/src/hir_analyses/arithmetic/positive_range.rs`) reads to recover the variable divisors `div_guard` refused |
| `loop_bounds_hoist` (optional) | `template_body`, `len_source`, `termination`, `may_throw_post_fault`, `trait_dispatch_rows` | runs late, so the length it hoists against is already stamped and a callee is admitted on its final exception set and termination proof; a trait call is admitted on the bodies of its dispatch rows |

---

## Complement — `loop_bounds_hoist`

`crates/2-sema/axle_sema/src/hir_analyses/loops/loop_bounds_hoist/` replaces a
counted loop nest's **per-iteration** bounds guards with ONE preheader precheck
per access group, then elides the in-body guards. It covers both
`for (i of L..n) { arr[i] }` and the counted `while`
(`i = L; while (i < n) { …; i = i + step }`, the dominant stdlib shape).

Where `range` proves an index in bounds at compile time, this pass proves it
*loop-invariant*: a runtime bound `n` unrelated to `arr.length` cannot be folded
away, but one check before the loop covers every `i < n`. It reaches a
**runtime-length `T[]`** whose index is affine in a counted loop's counters, a
shape neither the lowering-time symbolic length bound, `bounds_redundancy` nor
`relational` reaches.

The precheck is `HirBoundsPrecheck`
(`crates/0-base/axle_hir/src/stmt/bounds_precheck.rs`), stamped on the outermost
loop of the nest. It traps unless, over the whole nest, the group's smallest index
is `>= 0` and its largest index plus the access extent is `<= length` (and `<` the
index limit when one is stamped). Codegen transcribes it in the loop preheader
(`crates/3-codegen/axle_codegen/src/hir_codegen/loops/precheck.rs`, shared by
`for-of` ranges and the `while` / `for` builder).

The hoist is sound only under conditions the pass checks before stamping. The
authority is the soundness section of the module's `//!`:

| Obligation | Where it is held |
|---|---|
| the loop is counted and its induction exact: no wrap before the limit, a `while` comparing in the induction's own type | `nest.rs` (`induction_exact`) |
| the window comes from accesses that run on every iteration, and the body cannot be left early | `unconditional.rs` |
| one signed width, or none, so the kernel's wrap argument makes every elided index the checked one | `groups.rs`, `axle_sema_kernel::induction::span` |
| every value the precheck reads holds for the whole nest: the bound is loop-invariant (a body that reassigns it re-guards), the array's length and each place the index reads are unwritten and not declared inside | `bound_invariance.rs` (the one-sided proof), `keys.rs`, `writes.rs` |
| nothing in the region can move an array: no release, destructor, suspension or `synchronized` block, and no user call that is not stable (re-points no array, frees nothing, stores only scalars, lets no exception out, always returns or traps; see [`effects.md`](effects.md)) | `scan.rs`, `stable_callees.rs` |

The pass runs over the bodies `HirFunction::is_source_body` admits: not native,
not async, not a template body, and reached. A generic template is carried as its
class's `generic_body`, and the loop-node precheck does not survive the
per-instance clone, so hoisting the template would leave each instance elided with
no trap. The concrete **instance** (a carried body with
`is_template_body == false`) is hoisted instead, at use time, with its precheck
emitted straight to codegen. The stdlib collections therefore get the elision on
the instance, never on the template. `hir_passes::auto_vectorize` stamps the same
precheck type on a vector main loop.

---

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `loop_bounds_hoist` refuses a loop whose body calls a callee that is not stable | by design: a callee that loops, throws, recurses, frees, re-points an array or stores through a pointer may move what the precheck read | [`effects.md`](effects.md), [`relational/limits.md`](relational/limits.md) |
| Hoist of a generic template body | by design: the template is skipped and its concrete instance is hoisted, because the precheck does not survive the per-instance clone | `crates/2-sema/axle_sema/src/hir_analyses/loops/loop_bounds_hoist/run.rs` (`run`) |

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
