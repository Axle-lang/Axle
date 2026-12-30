# Value-range analysis — bounds-check & div-guard elision

**What.** The guard-elision analyses that run before the relational pass, and
the loop precheck tier (`loop_bounds_hoist`) that complements them.

**Why.** A runtime safety guard is dead when sema can prove the fact it checks.

**How to read it.** The terms and the rule, then the sub-pages, the order, the two
premise sections and the precheck tier.

| Term | Meaning |
|---|---|
| guard | the check emitted in front of an operation that can fail: an index outside the array, or a signed division by `0` or `-1` |
| stamp | the field sema writes on the HIR node to record its verdict; the guard is emitted unless it says `Elided` |

- Each analysis stamps its proof on the HIR; codegen reads the field and emits
  the guard or not, never re-deriving it (CONV-001).
- Every stamp here is optimisation-only: a pass that never runs, or cannot prove
  its case, leaves the guard in place
  ([soundness](value-range/range.md#soundness)).

| Question | Section |
|---|---|
| Which tier proves my guard? | [which proof reaches which guard](#which-proof-reaches-which-guard) |
| Why is a division still guarded inside a loop? | [position-independent facts](#position-independent-facts-before-the-motion-rows) |
| Why is a bounded store refused (E0820)? | [declared windows](#declared-windows--a-premise-and-its-proof) |
| Why is a runtime-bound loop still guarded? | [`loop_bounds_hoist`](#complement--loop_bounds_hoist) |

## Pages

| Page | Covers |
|---|---|
| [`value-range/range.md`](value-range/range.md) | forward abstract interpreter over an integer-interval lattice; elides array bounds checks on provably-bounded indices; threshold widening for loop fixpoints |
| [`value-range/sealed-tables.md`](value-range/sealed-tables.md) | the element interval of a local table only its own name reaches: `count[table[i]]` in bounds from the table's stores |
| [`value-range/return-summaries.md`](value-range/return-summaries.md) | the premise and result each function publishes, and how a call site checks the premise |
| [`value-range/nonneg-values.md`](value-range/nonneg-values.md) | the proven non-negative values codegen reads as `assume`s and as unsigned `div` / `rem` |
| [`value-range/interval-domain.md`](value-range/interval-domain.md) | the kernel lattice, transfer functions, index fitness, divisor predicates |
| [`value-range/div-guard.md`](value-range/div-guard.md) | signed `div`/`mod` UB guard elision (literal divisors + interval-backed variable divisors via `positive_range`) |
| [`value-range/arith-fit.md`](value-range/arith-fit.md) | the window obligation of an integer `+ - *`: the meaning a node carries, the verdict the range and precheck passes stamp, the one codegen table that reads both |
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
| `range` (`arith_fit`) | the operand intervals keep an integer `+ - *` inside its type | the overflow check of the operation |

---

## Scheduling

The bounds-elision tiers run in sequence, each pass only upgrading
`Checked → Elided`, and the stamp records which tier did it first
(`Stamped<BoundsCheckPolicy>`, [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md)). The schedule table is
`crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs`; the bounds-tier rows
(`range`, `bounds_dom`, `bounds_redundancy`) are built in `schedule_bounds.rs`.
The part that matters here, with `…` for rows that do not touch these guards:

```text
transforms:  … ─► peephole_cleanup ─► div_guard ─► licm ─► cse ─► … ─► auto_vectorize ─► …

analyses:    len_source ─► field_len ─► index_signedness ─► scalar_signedness
             ─► range ─► bounds_dom ─► bounds_redundancy
             ─► template_body ─► realloc_idiom ─► callee_writes ─► relational
             ─► … ─► positive_range
             ─► … ─► loop_bounds_hoist
```

`div_guard` is the one guard-elision row in the **transform** table: it reads only what
the program states (a literal, or a bounded slot's declared window), so it may run before
the code-motion rows and hand them a division that cannot trap. Every row that reads a
*flow* fact stays in the analyses, after the last motion row (see
[Position-independent facts](#position-independent-facts-before-the-motion-rows)).

| Row | Requires | Why the order |
|---|---|---|
| `field_len` (optional) | — | runs right after `len_source`; turns a class field's header-read length into the constant its allocator gave it (see [lowering-stamps/bounds-and-length.md](lowering-stamps/bounds-and-length.md)), which lets `bounds_dom` key a guard on the constant rather than on the base |
| `range` | `len_source` | reads the length source stamped on each access |
| `bounds_dom` | `range`, `len_source` | reads `range`'s stamps and the stamped length source |
| `bounds_redundancy` | `range`, `index_signedness` | reads `range`'s stamps and the lower-bound witness `relational::proven_nonneg_locals` |
| `positive_range` | `range` | reads the intervals `range` fills (`crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/positive_range.rs`) to recover the variable divisors `div_guard` refused. It folds into the plan `div_guard` wrote, and that row sits in the transform table, so no `requires` here can name it: phase order holds the position and `whole_order`'s tests pin it |
| `index_signedness` | — | runs *before* `range`, so an interval is no source for it: it classifies an index from the literal seed and from the declared window of a bounded slot the body never writes (`index_signedness/window_seed.rs`), both premises that need no interpretation. What `range` proves about an index or a range bound is filed in `nonneg_values` for the passes after it |
| `loop_bounds_hoist` (optional) | `template_body`, `len_source`, `termination`, `may_throw_post_fault`, `trait_dispatch_rows`, `callee_writes_final` | runs late, so the length it hoists against is already stamped and a callee is admitted on its final exception set and termination proof; a trait call is admitted on the bodies of its dispatch rows |

---

## Position-independent facts, before the motion rows

`licm` lifts a `let` into the preheader of a loop that may never run, `cse` shares a
value between two positions, and `auto_vectorize` widens a loop. A fact that is true at
the position of a node is not true where a motion row puts it: a divisor that is `>= 1`
only under `while (d > 0)`, lifted out of that loop, becomes a division by zero. So until the
last motion row has run, the HIR may carry only facts that hold at *every* position:

| Fact | Why it holds anywhere |
|---|---|
| a literal | its value is the text |
| the declared window of a slot the body never writes and never takes the address of | every store went through the window check, and no store is left to move |

`BoundedSlots` (`axle_sema_facts::int::bounded_slots`) is the one writer of "which bounded
slots are premises": `BoundedSlots::of(&HirFunction)` answers a `LocalId` or `ParamId` with
its window, and refuses (`None`) a slot the body writes or takes the address of
(`binding_writes` counts `&x`), a window with `lo > hi`, and an id declared twice. It is
recomputed per function and never persisted, because inlining and instantiation renumber
the ids a stored copy would be keyed by. Three rows read the windows, and `loop_unroll` reads the ceiling `trip_count` derives:

| Reader | What it reads the window for |
|---|---|
| `div_guard` (transform row, before `licm`) | a divisor read whose window floor is `>= 1` proves both the zero and the `INT_MIN / -1` fault impossible |
| `trip_count` | a `for` bound that is a premise slot gives `HirTripCount::AtMost(ceiling)` through `axle_interval::trip_ceiling`; never an exact count, and an empty range clamps to one header visit |
| `loop_unroll` (`decide.rs`, through the `trip_count` stamp) | a ceiling under `AUTOVEC_MIN_TRIP_COUNT` stamps `NoVectorize` |
| `index_signedness` (`window_seed`) | a window floor `>= 0` makes an index read non-negative |

What `range` proves stays where it is, after the motion rows, and raises its
stamps on the node there.

---

## Declared windows — a premise and its proof

A slot of a bounded integer type (`i32<0..28>`, [`../../language/types.md`](../../language/types.md))
declares a window narrower than its kind. The window is a **contract the compiler
proves**: every store into the slot is shown to fit, or the program is refused
(**E0820**); there is no run-time check. That is what makes the window a
**premise** the interval domain can read — a value read from the slot is inside
it because no value outside could be stored.

| Piece | Where | What it does |
|---|---|---|
| the window | `Window::declared` (`axle_interval::arith_fit`), `HirType::Bounded` | the algebra's window, inclusive both ends, refused (`None`) when reversed; a slot's type carries it, an expression's never does |
| the store marker | `hir_builder::expr::coerce::window_store` | at each boundary with a declared type (`let`, assignment, argument, `return`, the tail of a body, a field): the value as is when `infer_range` proves it inside the window, E0808 when it is a constant outside, else a `CheckedIntNarrowing` cast into the bounded type that **marks** an unproven store |
| the proof | `range/window.rs`, `range/driver.rs` (`prove_windows`), the `window_proof` row | interprets every body that holds a marker with `RangeMode::Window`; when the operand is proven inside the window ([`value_verdict`](value-range/arith-fit.md)) the cast becomes the plain conversion. The one writer of `HirCastExpr::discharge_window_check` |
| the refusal | `hir_checks::window_contract`, the `window_contract` row | a `Verify` row right after the proof: one E0820 per marker left, spanning the stored value |
| the premise | `int_type_range` (`axle_sema_facts::int::ty_range`), `seed_declared_windows`, `RangeCtx::declared_windows` (`range/driver.rs`, `range/ctx.rs`) | a bounded type answers its declared window; a bounded **parameter** is seeded with it on entry *and* after any write to it; a bounded **local** is met with it on every read, because a join or a widening loses the stored interval but not the contract; a call reads the result window its callee's signature declares (`CalleeSummaries::return_range`); a **field** read (`HirExprKind::Field`) answers the window its slot declares (`CalleeSummaries::field_window`, `RangeCtx::field_read`), looked up by the `(origin, index)` the read names — the read's own type is peeled and says nothing. The premise is the store check's: a bounded field of an `extern "C"` record is refused (E0749), and a store through a raw address is the one channel the check does not see. Only a window containing `0` is read: a field starts zero-filled (a class no constructor assigns it, a struct left default) and that implicit store passes no check, so a window excluding `0` stays unread and the access keeps its check |
| the transfer | `transfers::int_cast` | a checked narrowing into a bounded type yields its operand met with the window |

### The proof runs in every configuration

`window_proof` is a `Lower` row of the blocking-check table, first in it, and
`window_contract` its `Verify` successor; neither depends on an optional pass.
The proof starts from no parameter seed and no callee summary (the interprocedural
`nonneg_params` and `return_summary` rows are optional and run later), only from
what signatures declare. So the verdict is the same at `-O0`, `-O1`, under
`axle check` and in the editor, which is the property `PassTier` exists to hold: a
program accepted at one optimisation level is accepted at every other. The optional
`range` row never sees a marker: by the time it runs, each was withdrawn or refused.

`RangeMode::Window` writes nothing but that withdrawal — no bounds-check elision,
no `nonneg_values`, no loop-guard fact — so running the interpreter at `-O0` leaks
no optimisation into the floor.

### What proves a store

The interval interpreter's own transfers, not a second prover:

| Shape | Why it proves |
|---|---|
| `if (x >= 0 && x < 28) { … }` | `narrow_true` of `&&` narrows by both conjuncts, a local **or a parameter the body does not write** (a parameter's slot is an environment key, `env::param_slot`) |
| `if (x - 3 >= 0) { f(x - 3) }` | a local shifted by a bounded offset narrows too, when the held intervals prove the subtraction cannot wrap (`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/range/shifted.rs`); an offset that is itself a range gives the local a bound but not the expression, which stays a relational fact |
| `if (x < 0 \|\| x >= 28) { return 0; } …` | `narrow_false` of `\|\|` narrows by both, and `merge_branches` drops an arm that leaves the statement (`return`, `throw`, `break`, `continue`), so the code after the `if` sees only the false edge |
| `c ? x : y` under a guard | each arm of a ternary starts from its own edge of the condition |
| `x % 28` with `x` proven `>= 0` | `Interval::rem_by` |
| `x.min(27).max(0)` | the `min` / `max` call stamp (`IntExtremum`) |
| a read of another bounded local, parameter, field, or a call of a function declaring a bounded result | the premise above |

A guard on a parameter the body writes does not narrow it, a bounded local whose
address is taken reads as ⊤, and a store inside a `defer` is proven against no state
(it is interpreted dry, as the elision pass does), so each of those keeps its marker
and is refused with the hint to guard it.

Codegen reads no window off a type: `checked_narrow` lowers `T::exact(x)` only, into the
kind's own window, and a `CheckedIntNarrowing` whose target is bounded is an internal
error. `HirFunction::window_checks` lists the markers a body holds. The one window
codegen does read is a *stamp*: the `window_claims` row (optional, after `address_taken`)
writes `ParamAbiAttrs::window` and `HirFunction::result_window` on a function whose every
caller and every `return` the proof saw — not `main`, an export or a native, not a function
whose address is taken, not a machine or carried body, and a result only when the function
cannot raise — and codegen states them as LLVM `range` attributes
([`attrs-param.md`](../../codegen/optimization/attrs-param.md#range-on-a-bounded-integer-sema-owned-stamp-one-linkage-gate-here)).

Window refusals and limits:

| Case | Outcome |
|---|---|
| a guard on a field | does not narrow it; only a bounded field's declared window is read |
| a bounded parameter or result of an `extern` declaration or `extern "C"` export | **E0822**: a foreign caller is not held to the window |
| `as i32<0..28>` | **E0821**: a cast would skip the proof |
| a tail expression of another integer type that widens into the result's base | widened first, then held to the window like an explicit `return` |

---

## Complement — `loop_bounds_hoist`

`crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/` replaces a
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
(`crates/0-base/axle_hir/src/stmt/iteration/bounds_precheck.rs`), stamped on the outermost
loop of the nest. It traps unless, over the whole nest, the group's smallest index
is `>= 0` and its largest index plus the access extent is `<= length` (and `<` the
index limit when one is stamped). Codegen transcribes it in the loop preheader
(`crates/3-codegen/axle_codegen_lowering/src/loops/precheck.rs`, shared by
`for-of` ranges and the `while` / `for` builder).

The hoist is sound only under conditions the pass checks before stamping. The
authority is the soundness section of the module's `//!`:

| Obligation | Where it is held |
|---|---|
| the loop is counted and its induction exact: no wrap before the limit, a `while` comparing in the induction's own type | `nest.rs` (`induction_exact`) |
| the window comes from accesses that run on every iteration, and the body cannot be left early | `unconditional.rs` |
| one signed width, or none, so the kernel's wrap argument makes every elided index the checked one | `groups.rs`, `axle_sema_kernel::induction::span` |
| every value the precheck reads holds for the whole nest: the bound is loop-invariant (a body that reassigns it re-guards), the array's length and each place the index reads are unwritten and not declared inside | `bound_invariance.rs` (the one-sided proof), `places.rs` (the [`Place`](/crates/0-base/axle_hir/src/query/places/place.rs) of an array, refused through a shared object), `writes.rs` |
| nothing in the region can move an array: no release, destructor, suspension or `synchronized` block, and no user call that is not stable (re-points no array, frees nothing, stores only scalars, lets no exception out, always returns or traps; see [`effects.md`](effects.md)) | `scan.rs`, `stable_callees.rs` |

The pass runs over the bodies `HirFunction::is_source_body` admits: not native,
not a machine, not a template body, and reached. A generic template is carried as its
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
| Hoist of a generic template body | by design: the template is skipped and its concrete instance is hoisted, because the precheck does not survive the per-instance clone | `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_bounds_hoist/run.rs` (`run`) |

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
  L0 `axle_interval` (the interval lattice), `axle_sema_kernel` (the dataflow
  engines) and R-09
- [`shape.md`](shape.md) · [`effects.md`](effects.md) — the other analyses
- `crates/3-codegen/axle_codegen_lowering/src/mem/index/gep.rs` — the `Elided`
  consumer (bounds-check emission)
