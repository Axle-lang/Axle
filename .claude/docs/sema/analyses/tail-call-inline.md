# `tail_call` + `inline_decision`

Two analyses producing hints for codegen: one marks calls that may use the LLVM
`tail` qualifier, the other decides how eagerly a function body should be folded
into its callers.

**What.** `tail_call` finds `return f(args)` sites; `inline_decision` assigns each
function an `InlineHint`.
**Why.** Both are sema decisions. The `tail` qualifier and the inline attribute are
only as good as the facts behind them, and a size budget that spans the whole program
(how many sites a body lands in) is not something LLVM's per-call-site model computes.
**How.** `tail_call` records sites in a set, and `call_effects` projects that set onto
each call node. `inline_decision` reads the body's statement count and its expanded
count, then picks one of four tiers.

```text
tail_call ──▶ program.tail_call_sites ──call_effects──▶ HirCallExpr.effect.tail_position
                                                              │
                                                    codegen: `tail` qualifier

inline_expansion ──▶ expanded_size ──┐
own statement count ─────────────────┴─▶ inline_decision ─▶ HirFunction.inline_hint
                                                              │
                                  codegen: alwaysinline / inlinehint / noinline
```

## `hir_analyses/effects/tail_call.rs`

Detects a `return callee(args)` whose call can take the LLVM `tail` qualifier. The
pass only considers the canonical `Return(Some(Call(_)))` HIR shape — wrapped tail
calls (e.g. `return f() + 0;`) are not normalised back into tail position. It also
requires every argument to be a by-value scalar (`args_are_by_value_scalar`,
`a.ty.is_by_value_scalar()`): a call passing a non-scalar argument is not recorded,
because a tail call may not outlive a frame that still owns such a value.

The pass records sites into `program.tail_call_sites: HashSet<HirNodeId>`, through
its one write door `HirProgram::set_tail_call_sites`. A second
analysis, `call_effects`, then **projects** that set onto each call node:
`HirCallExpr.effect.tail_position` becomes `TailPosition::Tail`. Codegen reads the
per-node field (no map lookup) and emits the LLVM `tail` qualifier on the matching
call instruction — "sema decides, codegen reads" (CONV-001). See
[`lowering-stamps.md`](lowering-stamps.md) for the `call_effects` projection.

LLVM can then do **tail call optimisation**: reuse the current frame instead of pushing a new one.

### Relation to TRE

This analysis is the *hint*; the HIR-side rewriter that turns terminal recursion into an explicit loop is `self_tail_call` (TRE) — see [`../transforms/tail-call-tre.md`](../transforms/tail-call-tre.md). When a function qualifies for TRE, the recursion is removed outright; for the calls TRE can't convert (non-tail, mutual, ineligible), the `tail` qualifier is all the help LLVM gets.

## `hir_analyses/dispatch/inline_decision.rs`

Decides whether a function should be inlined at its call sites. A three-tier size
rule (`verdict`), each tier reading the count its own question needs, plus three
overrides that answer `Never`.

| Tier | Reads | Stamped as | Meaning |
|---|---|---|---|
| `Always` | the body's **own** statement count, at most `INLINE_ALWAYS_STMT_THRESHOLD` (`folds_into_caller`) | `InlineHint::Always` | fold it; codegen emits `alwaysinline` at `-O0` and for an authored `@inline(always)` |
| `Hint` | the **expanded** size, at most `INLINE_HINT_STMT_THRESHOLD`, or a small body the `Always` gates withdrew | `InlineHint::Hint` | `inlinehint`; LLVM's cost model decides |
| `None` | anything larger | `InlineHint::None` | LLVM's cost model decides, with no hint |

- **`Always` is an estimate, not a command.** The stamp is a statement about the body;
  the attribute is a statement about the optimisation level. From `-O1` LLVM's cost-model
  inliner runs, so the verdict there becomes an `inlinehint` and the model keeps its say
  (see `hir_codegen/optimization/attrs/inline_hint.rs`). The tier and the bodies it
  charges read one predicate, so they cannot disagree.
- **`Always` exclusions.** A function on a direct-call cycle is excluded, since
  `alwaysinline` on one is an LLVM hard error; a `uses_arena` body is excluded, since
  folding it merges two arena scopes.
- **The global budget.** The body threshold is local — the callee's size — and says
  nothing of how often the body lands. A body above
  `INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD` also answers to `inline_expansion::over_budget`:
  its expanded size times the call sites past the first must stay under
  `INLINE_GROWTH_BUDGET`, else it takes `Hint`. A small helper folded at many sites, and a
  chain of such helpers folded into one another, is what grows a whole program into `main`.
  The withdrawn set joins the cycle set as *unfoldable*, which both the tier and the
  expansion table read, so they still agree on what a body costs. The budget reads an
  expansion computed with every small body folded — an over-estimate — so it errs towards a
  call at `-O1`, never towards the explosion.
- **`Hint` on the expanded size.** Expanded is what the body becomes once its `Always`
  callees have landed in it, which is the size LLVM's cost model will see.
- **`None`** covers everything larger.

`is_native` / `is_async` short-circuit to `None` ahead of all three: there is no
Axle-side body to fold.

### The overrides that answer `Never`

`Never` sits ahead of the three tiers and is not a size verdict. It is the answer for:

- a body `branch_outline` moved out of a small caller (`HirFunction::split_from`), the heavy
  half of a growth path. Folding it back would undo the split the caller was made small by,
  so it carries `noinline`, and `folds_into_caller` refuses it — the journal names the refusal
  `SplitOutOfItsCaller`. See [`../transforms/branch-outline.md`](../transforms/branch-outline.md).
- a function the source declared `@heat(cold)` (`HirFunction::heat == Heat::Cold`): its caller
  asked for it to stay off the hot path, which folding it in would undo whatever its size. The
  journal names the refusal `DeclaredCold`.
- `@inline(never)` (`HirFunction::inline_request == InlineRequest::Never`), journaled
  `DeclaredNeverInline`.

`@inline(always)` makes `folds_into_caller` true whatever the size and `over_budget` stops
counting the body, but the cycle and arena gates still refuse it and leave `Hint`. Sema
refuses `@inline(always)` on a `@heat(cold)` function (E0001) instead of picking a winner.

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
    Never,   // noinline attribute: a body split out of its caller, or declared `@heat(cold)` / `@inline(never)`
}
```

### The expanded size, kept

The `Hint` tier is decided on a body's size **after** its `alwaysinline` callees
have been folded into it — a statement calling an `Always` callee does not stay
one statement, and the two counts diverge without limit. That table
(`inline_expansion::expanded_sizes`) is also stamped, as
`HirFunction.expanded_size: u32`. It reads the same `folds_into_caller` the tier
does — one predicate, so the count and the tier cannot come apart.

One reader: `axle_codegen::units`, which charges each function that weight
when it partitions the program's bodies into codegen units — no other pass computes
an expanded count, and a codegen-side one would be a shape derived in codegen
(CONV-001). A wrong value costs a worse-balanced partition and a longer build,
never a different program. Never serialised: a generic stdlib body is
monomorphised in the consuming compilation, which runs this pass itself.

## Why sema decides rather than LLVM alone

LLVM has its own inliner and inline-hint heuristics, but its decisions are IR-based (LoC, callee complexity). Sema computes the hint at HIR level — where the body budget and the expanded count both live, and where a body can be weighed against the growth folding it would cause program-wide, a count LLVM's per-call-site cost model does not compute — so codegen stamps `alwaysinline` / `inlinehint` without re-deriving anything.

## Why there is no `Never` tier

The size tiers are `Always`, `Hint` and `None`. `Never` is not a fourth size band: it
is an override that a structural fact (a split body, a declared cold or never-inline
function) imposes regardless of size, so it sits outside the threshold ladder.

The budget and the tiers bound what sema *offers*: `alwaysinline` at `-O0` and for an
authored demand, `inlinehint` where the cost model runs. Even a hint the model accepts
pays in code size, and a large body folded into a hot loop can cost more in instruction
cache than the call it replaces. Two consequences follow:

- Demoting a small body out of `Always` and promoting a large one into it are both
  measurable regressions, so the thresholds are calibrated against the benchmark corpus,
  not chosen as "conservative by default".
- No single size threshold separates the bodies that should stay out of line from the
  ones that should fold. A useful `noinline` has to key on something other than size.
  The tree has no such size-independent criterion: the only `noinline` source is the
  structural `Never` override above.

**Measurement protocol.** A harness that always runs the baseline first is biased towards
whichever side runs second. Alternate the order on each pass, and validate the harness on
an identical pair of binaries before trusting it: it must report no difference.

## See also

- [`effects.md`](effects.md) — may_throw + purity (consumed by inline_decision)
- [`../transforms/structural.md`](../transforms/structural.md) — `inline_trivial` transform (different: body substitution, not attribute)
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — attr emission
- [`../../codegen/binary/codegen-units.md`](../../codegen/binary/codegen-units.md) — the one consumer of `expanded_size`, and why `Always` bodies are replicated into every unit rather than partitioned

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `tail_call` matches only the canonical `Return(Some(Call(_)))` shape | Wrapped tail calls such as `return f() + 0;` are not normalised | A normalisation step before `tail_call` in the schedule |
| A `return` whose call passes a non-scalar argument | Not recorded as a tail site (`args_are_by_value_scalar`), so no `tail` qualifier | A widened argument rule in `hir_analyses/effects/tail_call.rs` |
| A `noinline` keyed on the cost of a call rather than the body size | Not built: `noinline` comes only from the structural `Never` overrides | A sema criterion in `hir_analyses/dispatch/inline_decision.rs` |
