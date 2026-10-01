# `tail_call` + `inline_decision`

Two analyses producing hints for codegen.

## `hir_analyses/effects/tail_call.rs`

Detects whether a `return` is in tail-call position: `return callee(args)` where
`callee(args)` is the function's last act (no pending cleanup, no defer). The pass
only considers the canonical `Return(Some(Call(_)))` HIR shape — wrapped tail calls
(e.g. `return f() + 0;`) are not normalised back into tail position.

The pass records sites into `program.tail_call_sites: HashSet<HirNodeId>`. A second
analysis, `call_effects`, then **projects** that set onto each call node:
`HirCallExpr.effect.tail_position` becomes `TailPosition::Tail`. Codegen reads the
per-node field (no map lookup) and emits the LLVM `tail` qualifier on the matching
call instruction — "sema decides, codegen reads" (CONV-001). See
[`lowering-stamps.md`](lowering-stamps.md) for the `call_effects` projection.

LLVM can then do **tail call optimisation**: reuse the current frame instead of pushing a new one.

### Relation to TRE

This analysis is the *hint*; the HIR-side rewriter that turns terminal recursion into an explicit loop is `self_tail_call` (TRE) — see [`../transforms/tail-call-tre.md`](../transforms/tail-call-tre.md). When a function qualifies for TRE, the recursion is removed outright; for the calls TRE can't convert (non-tail, mutual, ineligible), the `tail` qualifier is all the help LLVM gets.

## `hir_analyses/dispatch/inline_decision.rs`

Decides whether a function should be inlined at its call sites. A
three-tier rule (`verdict`), each tier reading the count its own question
needs:

- `Always` — the source declared `inline fn`, **or** the body's **own**
  statement count is ≤ `INLINE_ALWAYS_STMT_THRESHOLD` (`folds_into_caller`). At
  `-O0` nothing but `always-inline` runs, so this *is* the decision: no cost
  model sits behind it to weigh code growth against the call it removes. The
  keyword is the author's own answer to that question, and the language's only
  spelling for it — `Hint` is not the request honoured but a nudge LLVM's cost
  model is free to decline, which costs a callee its constant arguments. The two
  routes meet in one predicate, so the tier and the bodies it charges cannot
  disagree. Excluded, for the request as for the budget: a function on a
  direct-call cycle (`alwaysinline` on one is an LLVM hard error) and a
  `uses_arena` body (folding it merges two arena scopes).

  The body threshold is local — the callee's size — and says nothing of how
  often the body lands. A body above `INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD`
  (8) also answers to a global count, `inline_expansion::over_budget`: its
  expanded size times the call sites past the first must stay under
  `INLINE_GROWTH_BUDGET`, else it takes `Hint`. A sixteen-statement helper
  folded at forty sites, and a chain of such helpers folded into one another, is
  what grows a whole program into `main`. The withdrawn set joins the cycle set
  as *unfoldable*, which both the tier and the expansion table read, so they
  still agree on what a body costs. The budget reads an expansion computed with
  every small body folded — an over-estimate — so it errs towards a call at
  `-O0`, never towards the explosion. An `inline fn` is never withdrawn for the
  budget: the keyword is the author's own measurement.
- `Hint` — the body's **expanded** size is ≤ `INLINE_HINT_STMT_THRESHOLD`, or
  the source declared `inline fn` and the `Always` gates above refused it.
  Expanded is what the body becomes once its `Always` callees have landed in it,
  which is the size LLVM's cost model will see.
- `None` — anything larger.

`is_native` / `is_async` short-circuit to `None` ahead of all three: there is no
Axle-side body to fold.

`Never` sits ahead of the three as well, and is not a size verdict: it is the
answer for a body `branch_outline` moved out of a small caller
(`HirFunction::split_from`), the heavy half of a growth path. Folding it back
would undo the split the caller was made small by, so it carries `noinline` and
`folds_into_caller` refuses it — the journal names the refusal
`SplitOutOfItsCaller`. See [`../transforms/branch-outline.md`](../transforms/branch-outline.md).
A function the source declared `@heat(cold)` (`HirFunction::heat == Heat::Cold`)
takes `Never` for the same reason from the other side: its caller asked for it
to stay off the hot path, which folding it in would undo whatever its size —
the journal names that refusal `DeclaredCold`. `inline fn` beside `@heat(cold)`
never reaches here: the function builder refuses the pair (E0001).

There is no shape recognition: a `return <leaf>`, a `return g(args)` wrapper and
an `if (c) return X; return Y` all measure few enough statements for the
`Always` budget, which then covers them under the *same* gates a shape test
would have bypassed.

Stored on `HirFunction.inline_hint: InlineHint`. Codegen attaches `alwaysinline` / `inlinehint` / (nothing) / `noinline` on the LLVM declaration.

```rust
pub enum InlineHint {
    None,    // nothing: LLVM's cost model decides (default)
    Hint,    // inlinehint attribute
    Always,  // alwaysinline attribute
    Never,   // noinline attribute: a body split out of its caller, or declared `@heat(cold)`
}
```

### The expanded size, kept

The `Hint` tier is decided on a body's size **after** its `alwaysinline` callees
have been folded into it — a statement calling an `Always` callee does not stay
one statement, and the two counts diverge without limit. That table
(`inline_expansion::expanded_sizes`) is also stamped, as
`HirFunction.expanded_size: u32`. It reads the same `folds_into_caller` the tier
does, so a caller of an explicit `inline fn` is charged the body it will really
receive — one predicate, so the count and the tier cannot come apart.

One reader: `axle_codegen::units::plan`, which charges each function that weight
when it packs the program's bodies into codegen units — no other pass computes
an expanded count, and a codegen-side one would be a shape derived in codegen
(CONV-001). A wrong value costs a worse-balanced partition and a longer build,
never a different program. Never serialised: a generic stdlib body is
monomorphised in the consuming compilation, which runs this pass itself.

## Why sema decides rather than LLVM alone

LLVM has its own inliner and inline-hint heuristics, but its decisions are IR-based (LoC, callee complexity). Sema computes the hint at HIR level — where the body budget and the expanded count both live, and where `always-inline` at `-O0` is the only inliner that will run — so codegen stamps `alwaysinline` / `inlinehint` without re-deriving anything.

## See also

- [`effects.md`](effects.md) — may_throw + purity (consumed by inline_decision)
- [`../transforms/structural.md`](../transforms/structural.md) — `inline_trivial` transform (different: body substitution, not attribute)
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — attr emission
- [`../../codegen/binary/codegen-units.md`](../../codegen/binary/codegen-units.md) — the one consumer of `expanded_size`, and why `Always` bodies are replicated into every unit rather than partitioned

## Why there is no `Never` tier

At `-O0` the only inliner that runs is `always-inline`, so no cost model can
weigh code growth against the call it removes: a transitive budget has nothing
to hold on to. Measured, threshold by threshold:

| change | measured effect at `-O0` |
|---|---|
| demote `StringBuilder.append` (own 6, expanded 17) | `churn` **+157 %** |
| demote `StringBuilder._writeI64` (own 15, expanded 31) | `int_format` **+22 %** |
| demote `hashStringSeeded` (own 14, expanded 124) | `strmap_intensive` **+7.6 %** |
| *add* a body to the `Always` tier (threshold 16 → 48) | `hashmap_mixed` **+15.7 %** |

The last row is the instructive one: inlining **more** costs too, a large body
folded into a hot loop paying more in I-cache than the call it replaces. The
`Always` tier is therefore calibrated, not conservative by default.

The calibration governs the **budget**, which is the compiler guessing. It does
not extend to `inline fn`, where the author has already weighed the trade — and
where the alternative is a call the body was written to avoid. Every row above
measures a stdlib function, and the stdlib declares no `inline fn` at all, so
the budget's calibration is untouched by the request being honoured.

And no size threshold separates the two extremes: `hashStringSeeded` measures
124, `StringBuilder.appendChar` 122. A useful `noinline` must key on something
other than size — hence the amortised-guard criterion, which can only bite at
`-O1`+.

**Measurement protocol.** A harness that always runs A first reported +1.7 % on
**identical** binaries. Alternate the order each pass, and validate the harness
on an identical pair before trusting it: it must answer "noise". Observed
per-pass spread: ±20 %, residual bias ~1 %.
