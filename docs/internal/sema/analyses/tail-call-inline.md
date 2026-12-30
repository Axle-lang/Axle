# `tail_call` + `inline_decision`

**This page covers** two analyses that produce hints for codegen: `tail_call`
marks calls that may take the LLVM `tail` qualifier, and `inline_decision` decides
how eagerly a function body should be folded into its callers.

| | `tail_call` | `inline_decision` |
|---|---|---|
| Source | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/tail_call.rs` | `crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/inline_decision.rs` |
| Writes | `HirCallExpr.effect.tail_position`, on every call | `HirFunction::inline_hint`, `HirFunction::expanded_size` |
| Codegen reads | the `tail` qualifier on the call instruction | `alwaysinline` / `inlinehint` / nothing / `noinline` on the declaration |

**What.** `tail_call` finds `return f(args)` sites; `inline_decision` assigns each function an `InlineHint`.

**Why.** Both are sema decisions. The `tail` qualifier and the inline attribute are only as good as the facts behind them, and a size budget that spans the whole program (how many sites a body lands in) is not something LLVM's per-call-site model computes.

**How.** `tail_call` stamps each call node directly. `inline_decision` reads the body's statement count and its expanded count, then picks one of four hints.

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| `HirCallExpr.effect.tail_position` | `tail_call`, then `tail_call_post_fault` | nothing still needs this frame once the callee starts | `expr/calls.rs` (`allow_tail_call`) | `No`: an ordinary call |
| `HirFunction::inline_hint` | `inline_decision` | a size tier or a structural reason to keep the body out of line | `optimization/attrs/inline_hint.rs` | `None`: LLVM's cost model decides |
| `HirFunction::expanded_size` | `inline_decision` | the body's size after its `Always` callees land | `units.rs` partitioning | a worse-balanced partition, same program |

Guard: the unit tests in `dispatch/inline_decision.rs` and `effects/tail_call.rs`.

```text
tail_call ──▶ HirCallExpr.effect.tail_position
                     │
           codegen: `tail` qualifier

inline_expansion ──▶ expanded_size ──┐
own statement count ─────────────────┴─▶ inline_decision ─▶ HirFunction.inline_hint
                                                              │
                                  codegen: alwaysinline / inlinehint / noinline
```

## `tail_call`

Detects a `return callee(args)` whose call can take the LLVM `tail` qualifier. The
detector is conservative:

- **Shape.** Only the canonical `Return(Some(Call(_)))` HIR shape is recognised —
  wrapped tail calls (e.g. `return f() + 0;`) are not normalised back into tail
  position, and an implicit tail result (a block whose `result` is a call) is not
  tagged.
- **Where it looks.** The walk descends `if` / `else if` / `else`, `while`,
  `do-while`, `for-of` and `try` / `catch` / `finally` bodies. A `return f()` inside
  a C-style `for` or a bare nested block stays untagged; every other statement kind
  is listed explicitly, so a new `HirStmtKind` breaks compilation instead of being
  dropped.
- **Arguments.** Every argument must be a by-value scalar (`a.ty.is_by_value_scalar()`) or the function's own read-only parameter passed on as the storage it was given (`read_only_forwarding`, asked through `HirCallExpr::argument_reaches`, which keeps the stamp only while the argument still is that parameter).

  Any other argument is not recorded, because a tail call may not outlive a frame that still owns such a value: a pointer into a caller alloca passed through a `tail` call lets LLVM release that alloca before the jump, whereas a read-only parameter's storage belongs to the caller's caller.

- **Exceptions.** The call must leave no exception to check for, since the check runs
  in this frame and so does the failure record a raising callee is handed.

  | Callee | May carry `tail` |
  |---|---|
  | a function or method `may_throw` proves clean | yes |
  | one that may raise | no |
  | a value of the C ABI, a bare code address | yes |
  | a closure, a trait slot, an unresolved body | no |

The pass is the sole writer of `HirCallExpr.effect.tail_position`. It first resets
every call to `TailPosition::No`, then stamps `TailPosition::Tail` on each
recognised site. Its rerun after the analyses-phase rewrites (`tail_call_post_fault`)
therefore clears a stamp a rewrite made stale.

The fact sits on the call it describes, rather than in a table keyed by node id,
which would lose every call a rewrite re-minted. Codegen reads the per-node field and
emits the `tail` qualifier on the matching call instruction, which is "sema decides,
codegen reads" (CONV-001).

Guard: `stamp_freshness.rs`'s
`test_every_tail_call_is_returned_with_arguments_that_leave_nothing_in_the_frame`, which holds
every `Tail` on the final bodies of the corpus to a `return f(..)` whose arguments are scalars or
forwarded read-only parameters.

**The journal.** Each returned call the walk reaches files one line at the call (`Subject::TailQualifier`):

- `ReturnedCallTakesOnlyScalars` when every argument is a by-value scalar;
- `ReturnedCallTakesNothingFromThisFrame` when at least one is a forwarded read-only parameter and the rest are scalars;
- the refusal `ArgumentNotByValueScalar`, naming the first argument that is neither;
- or the refusal `ReturnedCallMayRaise`, when the check that follows the call needs this frame.

The verdict (`TailVerdict`, `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/tail_call/verdict.rs`) is one value the stamp and the line both read. Each run files under its own row label, `tail_call` or `tail_call_post_fault`.

A `return` whose value is not a call, a call under a `for` or a bare block (the walk does not descend there), and an implicit tail result are not candidates and file nothing.

The tests are `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/tail_call/journal_tests.rs`.

**Fresh after the rewrites.** `fault_lower`, `accessor_coalesce` and `narrowing_roundtrip` rebuild nodes under fresh ids, so a call they moved or copied is not in the set `tail_call` built before them.

The optional row `tail_call_post_fault` runs the same walk again on the rewritten bodies (`tail_call::compute_after_rewrites`), and `call_effects_post_fault` projects it.

The projection stamps **both** ways, so a `Tail` the fresh set no longer holds is cleared rather than kept:

| Row | Set it reads | What a call ends with |
|---|---|---|
| `tail_call` → `call_effects` | the sites of the lowered bodies | `Tail` exactly at those sites |
| `tail_call_post_fault` → `call_effects_post_fault` | the sites of the rewritten bodies | `Tail` exactly at those sites, any earlier `Tail` cleared |

Skipped at `-O0` with every optional row, the first projection stands; a stale `Tail` there costs nothing, because none of the three rewrites ran either.

A test of `call_effects` pins the clearing and that every `Tail` reaching codegen is a site of the final set.

LLVM can then do **tail call optimisation**: reuse the current frame instead of
pushing a new one. The qualifier is a hint that permits it; the strict `musttail`
form needs ABI and frame discipline the front end does not verify, so it is the
rewriter's business, not this analysis's.

### Relation to TRE

This analysis is the *hint*; the HIR-side rewriter that turns terminal recursion
into an explicit loop is `self_tail_call` (TRE) — see
[`../transforms/tail-call-tre.md`](../transforms/tail-call-tre.md). When a function
qualifies for TRE, the recursion is removed outright; for the calls TRE can't
convert (non-tail, mutual, ineligible), the `tail` qualifier is all the help LLVM
gets.

## `inline_decision`

Decides whether a function should be inlined at its call sites. A three-tier size
rule (`verdict`), each tier reading the count its own question needs, plus
overrides that answer `Never`. a native and a machine short-circuit to `None`
ahead of everything: there is no Axle-side body to fold.

| Hint | Reads | Stamped as | Meaning |
|---|---|---|---|
| `Always` | the body's **own** statement count, at most `INLINE_ALWAYS_STMT_THRESHOLD` (`folds_into_caller`), or a requested fold (`@inline(always)` or `InlineRequest::Demanded`) | `InlineHint::Always` | fold it; codegen emits `alwaysinline` at `-O0` and for a requested fold |
| `Hint` | the **expanded** size, at most `INLINE_HINT_STMT_THRESHOLD`, or a small body the `Always` gates withdrew | `InlineHint::Hint` | `inlinehint`; LLVM's cost model decides. A split build defines it in every codegen unit so the model can see it |
| `None` | anything larger | `InlineHint::None` | LLVM's cost model decides, with no hint. A split build still defines it in every codegen unit up to `CODEGEN_UNIT_REPLICATE_MAX_STMTS` |
| `Never` | a structural fact, not a size (see below) | `InlineHint::Never` | `noinline` |

The thresholds are in `axle_common::limits`. The two budgets rank one scale, and
`Hint` is the wider, because "worth suggesting" contains "small enough to force".

- **`Always` is an estimate, not a command.** The stamp is a statement about the
  body; the attribute is a statement about the optimisation level. From `-O1`
  LLVM's cost-model inliner runs, so the verdict there becomes an `inlinehint` and
  the model keeps its say (see
  `crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/inline_hint.rs`).
  A requested fold (`@inline(always)` or `InlineRequest::Demanded`) stays
  `alwaysinline` at every level: that is a demand, not an estimate. The tier and
  the bodies it charges read one predicate, so they cannot disagree.
- **`Always` exclusions.** A function on a direct-call cycle is excluded, since
  `alwaysinline` on one is an LLVM hard error; a `uses_arena` body is excluded,
  since folding it merges two arena scopes. These gates bind a requested fold
  too, which then takes `Hint`.
- **The global budget.** The body threshold is local: it is the callee's size, and
  says nothing of how often the body lands.
  - A body above `INLINE_ALWAYS_UNCONDITIONAL_STMT_THRESHOLD` also answers to
    `inline_expansion::over_budget`. Its expanded size times the call sites past the
    first must stay under `INLINE_GROWTH_BUDGET`, else it takes `Hint`.
  - A small helper folded at many sites, and a chain of such helpers folded into one
    another, is what grows a whole program into `main`.
  - The withdrawn set joins the cycle set as *unfoldable*. The tier and the expansion
    table both read it, so they still agree on what a body costs.
  - The budget reads an expansion computed with every small body folded. That is an
    over-estimate, so it errs towards a call at `-O1`, never towards the explosion.
  - A requested fold body is never charged.
- **`Hint` on the expanded size.** Expanded is what the body becomes once its
  `Always` callees have landed in it, which is the size LLVM's cost model will see.

There is no shape recognition: a `return <leaf>`, a `return g(args)` wrapper and an
`if (c) return X; return Y` all measure few enough statements for the `Always`
budget, which then covers them under the *same* gates a shape test would have
bypassed.

### The overrides that answer `Never`

`Never` sits ahead of the size tiers and is not a size verdict.

`HirFunction::is_kept_out_of_line` is the one predicate for it (`inline_trivial`, `factory_inline` and `ctor_inline` read the same answer, so the sema-side substitution and the LLVM hint cannot disagree). It is the answer for:

- a body `branch_outline` moved out of a small caller (`HirFunction::split_from`),
  the heavy half of a growth path. Folding it back would undo the split the caller
  was made small by, so it carries `noinline`, and `folds_into_caller` refuses it.
  See [`../transforms/branch-outline.md`](../transforms/branch-outline.md).
- a function the source declared `@heat(cold)` (`HirFunction::heat == Heat::Cold`):
  its caller asked for it to stay off the hot path, which folding it in would undo
  whatever its size.
- `@inline(never)` (`HirFunction::inline_request == InlineRequest::Never`).

A requested fold (`@inline(always)` or `InlineRequest::Demanded`) makes
`folds_into_caller` true whatever the size and `over_budget` stops counting the
body, but the cycle and arena gates still refuse it and leave `Hint`. Sema refuses
`@inline(always)` on a `@heat(cold)` function (E0001) instead of picking a winner.

### The decision journal

Every function files one verdict, a body kept out of line included, so "why was
this not inlined" has an answer:

- **applied**: `AuthoredInlineAlways`, `BodyWithinUnconditionalInlineThreshold`, `AuthoredInlineAlwaysFoldRefused`, `BodyWithinAlwaysThresholdHeldToHint`, `BodyWithinHintThreshold`, `DemandedInlineAlways`, `DemandedInlineFoldRefused`.
- **declined**: `BodyNotAnalysable` (native or machine), `DeclaredCold`, `DeclaredNeverInline`, `SplitOutOfItsCaller`, `BodyTooLarge`.

### The stamp

Stored on `HirFunction.inline_hint: InlineHint`, written through `set_inline_hint`.
Codegen attaches the matching attribute on the LLVM declaration.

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
have been folded into it — a statement calling an `Always` callee does not stay one
statement, and the two counts diverge without limit. That table
(`inline_expansion::expanded_sizes`, in
`crates/2-sema/axle_sema_passes/src/hir_analyses/shared/inline_expansion.rs`) is also
stamped, as `HirFunction.expanded_size: u32`, saturating. It reads the same
`folds_into_caller` the tier does — one predicate, so the count and the tier cannot
come apart.

One reader: `axle_codegen_lowering::units`, which charges each function that weight when it
partitions the program's bodies into codegen units — no other pass computes an
expanded count, and a codegen-side one would be a shape derived in codegen
(CONV-001). A wrong value costs a worse-balanced partition and a longer build,
never a different program. Never serialised: a generic stdlib body is monomorphised
in the consuming compilation, which runs this pass itself.

## Why sema decides rather than LLVM alone

LLVM has its own inliner and inline-hint heuristics, but its decisions are IR-based
(LoC, callee complexity). Sema computes the hint at HIR level — where the body
budget and the expanded count both live, and where a body can be weighed against the
growth folding it would cause program-wide, a count LLVM's per-call-site cost model
does not compute — so codegen stamps `alwaysinline` / `inlinehint` without
re-deriving anything.

## Why `Never` is not a size tier

The size tiers are `Always`, `Hint` and `None`. `Never` is not a fourth size band:
it is an override that a structural fact (a split body, a declared cold or
never-inline function) imposes regardless of size, so it sits outside the threshold
ladder.

The budget and the tiers bound what sema *offers*: `alwaysinline` at `-O0` and for an
authored demand, `inlinehint` where the cost model runs. Even a hint the model
accepts pays in code size, and a large body folded into a hot loop can cost more in
instruction cache than the call it replaces. Two consequences follow:

- Demoting a small body out of `Always` and promoting a large one into it are both
  measurable regressions, so the thresholds are calibrated against the benchmark
  corpus, not chosen as "conservative by default".
- No single size threshold separates the bodies that should stay out of line from
  the ones that should fold. A useful `noinline` has to key on something other than
  size. The tree has no such size-independent criterion: the only `noinline` source
  is the structural `Never` override above.

**Measurement protocol.** A harness that always runs the baseline first is biased
towards whichever side runs second. Alternate the order on each pass, and validate
the harness on an identical pair of binaries before trusting it: it must report no
difference.

## See also

- [`effects.md`](effects.md) — `may_throw`, consumed by `tail_call`
- [`../transforms/structural.md`](../transforms/structural.md) — `inline_trivial` transform (different: body substitution, not attribute)
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — attr emission
- [`../../codegen/binary/codegen-units.md`](../../codegen/binary/codegen-units.md) — the one consumer of `expanded_size`, and why `Always`, `Hint` and small unstamped bodies are replicated into every unit rather than partitioned

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `tail_call` matches only the canonical `Return(Some(Call(_)))` shape | Wrapped tail calls such as `return f() + 0;` are not normalised | A normalisation step before `tail_call` in the schedule |
| A `return` whose call passes a non-scalar argument other than the function's own read-only parameter handed on whole | Journalled as refused at that argument, so no `tail` qualifier | A widened argument rule in `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/tail_call.rs` |
| A `return f()` inside a C-style `for` or a bare nested block | Not descended into, so untagged | A position-aware walk in `tail_call.rs` |
| A `noinline` keyed on the cost of a call rather than the body size | Not built: `noinline` comes only from the structural `Never` overrides | A sema criterion in `crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/inline_decision.rs` |
