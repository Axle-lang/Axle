# Transforms — pre-check vs post-check

Driver: `hir_passes::transforms_schedule::{run_pre_check, run_post_check}`, called either side of blocking checks by `SemaPipeline`.

**Scheduling:** The two halves are pass tables run by `axle_sema_kernel::pass::Pipeline`. Every row declares a `PassTier`, and `check_order` rejects a table that puts an `Optimise` row before a `Verify` one. Row order is the authored order (pinned by unit tests); `requires` encodes intra-half dependencies (`self_tail_call` after `inline_trivial`, `cse` after `licm`, `dce` after both, …), validated by `Pipeline::try_new` in every build profile.

**Testing:** A combined `run` function (= `run_pre_check` + `run_post_check`, `#[cfg(test)]` in `hir_passes/pipeline.rs`) exists for fixtures with no checks to interleave.

**Configuration:** Toggle via `TransformsToggle` (each field is a row's `gate`); presets via `PipelineConfig` ([`../pipeline/config.md`](../pipeline/config.md)).

## Pre-check transforms (before safety walkers)

| Order | Pass | Module | Role |
|---|---|---|---|
| 1 | `const_fold` | `const_fold.rs` | Fold pure literal arithmetic (`2 + 3` → `5`, `!true` → `false`) |
| 2 | `peephole` | `peephole.rs` | Expression-level rewrites — `x + 0`, `x * 1`, `x == x`, etc. |
| 3 | `abs_idiom` | `abs_idiom.rs` | Statement-pair — recognises `if x<0 { x = -x }` as `abs(x)` |
| 4 | `array_idioms` | `array_idioms/` | `for i { a[i] = c }` → `HirStmtKind::ArrayFill`; `for i { dst[i] = src[i] }` → `ArrayCopy` |
| 5 | `factory_inline` | `factory_inline/` | Splices a factory's returned allocation into its `let x = f(args)` site, so `escape_promote` sees an allocation instead of a call it cannot look through — see [`factory-inline.md`](factory-inline.md). **Skipped by LSP** |
| 6 | `ctor_inline` | `ctor_inline/` | Splices a synth-only-dtor owned container's ctor in at its `let p = new C(...)` site (`self` → local receiver) so `escape_promote` can arena-promote the owned children — see [`escape-promote.md`](escape-promote.md). **Skipped by LSP** |
| 7 | `escape_promote` | `escape/` | Marks non-escaping allocations as stack, arena-promotes scope-only ones (incl. the inlined owned graph) — see [`escape-promote.md`](escape-promote.md) |

See [`arithmetic-folds.md`](arithmetic-folds.md) for const_fold + peephole + abs_idiom grouped.
See [`array-idioms.md`](array-idioms.md) for memset/memcpy recognition.

## Interleaved with safety walkers

These four are rows of the blocking-check schedule (`hir_builder/pipeline/checks_schedule.rs`), not of the transform tables.

| Pass | Module | Position | Role |
|---|---|---|---|
| `refcount_balance` | `refcount_balance.rs` | After `ownership::check`, before `drop_insertion` | Inserts `RefcountInc` at every alias site of a `HeapShared` binding (`let q = p`, `q = p`, arg passed to a `HeapShared` parameter). Pairs with the per-scope `RefcountDec` emitted by `drop_insertion`. Alias sites inside a value-position block (a `match` arm body `=> { let q = p; q }`) are reached through `visitor::rewrite_value_blocks`, which the bare `walk_stmt_rewrite` skeleton does not enter. |
| `field_reclaim` | `field_reclaim/` | After `refcount_balance`, before `drop_insertion` | Reclaim-on-reassignment for owned **fields**: prepends a cleanup of the OLD `receiver.field` value (the destructor's own `FreeArray`/`DropObject` shape, via `synth_dtor::field_cleanup`) before an eligible `receiver.field = V` store, so a reallocated owned field (`StringBuilder._reserve`'s `self.data = bigger`) frees its old buffer at the store rather than leaking it. Whole-program eligibility: a field is reclaimed only when it is a standalone-class single-owner slot, never aliased-out anywhere, and every store moves in a unique fresh owner — any doubt ⇒ no reclaim (a bounded leak, never a double-free). The reclaim frees each superseded value; `drop_insertion` frees the final one (disjoint). |
| `drop_insertion` | `drop_insertion/` | After `refcount_balance`, before `exception_check` | Per-binding classification emitting `RefcountDec` (an expr) / `Free` / `FreeArray` / `DropArray` (tier-aware: `libc::free` vs `__axle_runtime_huge_free`) / `StringFree` / `MutexDestroy` / `StackDtor` / `DropOwnedObject` (dtor-then-`libc::free` for an owned heap object — the `try_unwrap` recovery) / `WeakDec` cleanup statements at every exit edge of each scope (fall-through, `Return`, `Throw`, `Break`, `Continue`) and at each `defer` flush. Origin collapse merges aliases through a shared `OriginMap` so a single cleanup fires per allocation. The walker is split across `mod.rs` (block driver + predicates), `handle_stmt.rs` (per-statement dispatch), `emit_dec.rs` (per-binding cleanup shape), `collectors.rs` (anti-double-free pre-walks), `walker_ops.rs` (scope-exit dec mechanics) and `local_reclaim.rs` (reclaim-on-reassignment for owned **locals** — the sibling of the `field_reclaim` pass). At an eligible `s = V` reassignment of an owned single-owner local it prepends `mk_dec_stmt(s)` — the identical origin-aware cleanup (`DropArray` header/tier-correct, not a bare `Free`) the local gets at scope exit — freeing the superseded buffer. Eligibility is a flow-insensitive **floor** (`local_reclaim::eligible_reassigned_locals`): a reclaimable owned type, a fresh-alloc initialiser, reassigned, never moved/aliased out, every assigned value a direct fresh allocation; the move predicates are shared with `field_reclaim` through `hir_shared::reclaim_facts`. A **flow-sensitive** refinement (`local_flow` + the `local_cfg` HIR→CFG bridge) adds the sites the floor's "never aliased anywhere" gate misses — a local aliased early (`let a = s`) but freshly reassigned since uniquely owns its later values — by solving a per-slot `Unique`/`Aliased` lattice with the kernel engine `axle_sema_kernel::dataflow::forward_dataflow` over the body's CFG (linear / `if` / `while` / nested blocks; bails to the floor on any other control flow or a candidate inside intra-expression control flow), reclaiming at each store where the slot is `Unique` entering it (keyed by the assignment's node id, `flow_extra_sites`). Both statement-position (`s = V;`) and tail-position (`if { s = V }`, `{ …; s = V }`) reassignments are reclaimed. It also stamps `HirProgram::call_site_unwind_cleanups` via `stamp_throwing_calls`: for every throwing `Call`, **every ctor-invoking allocation expression** (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc`) **and every `Await` / `AwaitTimeout`** (they poll for a coroutine/thread throw after the runtime consume), the node id maps to the owned-local cleanups active at that site; codegen re-emits them on the no-enclosing-try unwind edge. Value-position blocks (a `match` arm body `=> { let s = …; s.n }`) are reached through `visitor::rewrite_value_blocks` and rewritten as their own scope, so an owning binding declared inside one is cleaned up: a scalar (`is_returnable_pod`) tail result frees every owning binding in the arm (a copy cannot alias freed storage), an owning tail result is kept alive (ownership transfers out) — the same hoist as the `Return` path. |
| `return_widening` | `return_widening.rs` | After `return_type::check` | Widens narrow return expressions to the declared return type once it has been validated. |

## Post-check transforms (after safety walkers)

| Order | Pass | Module | Role |
|---|---|---|---|
| 7 | `inline_trivial` | `inline_trivial/` | Substitutes small pure callees inline. **Skipped by LSP** |
| 8 | `self_tail_call` | `self_tail_call/` | Tail-recursion → `while(true)` loop — see [`tail-call-tre.md`](tail-call-tre.md). **Skipped by LSP** |
| 9 | `const_fold_cleanup` | `const_fold.rs` | The pre-check catalogue, run again: `inline_trivial` substitutes an argument for its parameter verbatim, so it manufactures `x + 0` / `2 + 3` after `const_fold` and `peephole` have had their turn. |
| 10 | `peephole_cleanup` | `peephole.rs` | Idem — folds the identities the inliner exposed. |
| 11 | `safe_field_narrow` | `safe_field_narrow.rs` | `obj?.field` → `obj.field` when the receiver's static type is a non-null pointer wrapper (`HeapOwned`/`HeapShared`/`HeapWeak`/`Borrow`/`ArenaRef`, via `HirType::is_nonnull_pointer`) — the null guard is dead, so codegen emits the flat field load instead of the alloca + three-block null-check. Rewrites only the access node's kind; the `Nullable(inner)` result type is kept (a safe superset). Runs after `inline_trivial` (sees inlined receivers). **Skipped by LSP** |
| 12 | `licm` | `licm/` | Hoists loop-invariant scalar `let`s into the pre-header — see [`licm.md`](licm.md). **Skipped by LSP** |
| 13 | `cse` | `cse/` | Folds a repeated pure-arithmetic subexpression into one temporary — see [`cse.md`](cse.md). **Skipped by LSP** |
| 14 | `dce` | `dce.rs` | Drops unused `let` bindings + unreachable statements. **Skipped by LSP** |
| 15 | `uninit_alloc` | `uninit_alloc/` | Skips calloc zero-fill when `let arr = T[N]` is fully overwritten — codegen swaps for `malloc` |
| 16 | `monotonic_break` | `monotonic_break/` | Rewrites `for { if !flag { … flag = true on cond … } }` as `for { if flag break; … }`, for `for-of` and for a C-style `for` whose header owns its induction — see [`monotonic-break.md`](monotonic-break.md) |
| 17 | `auto_vectorize` | `auto_vectorize/` | Affine element-wise loops → SIMD main loop + scalar tail — see [`../../simd/auto-vectorize.md`](../../simd/auto-vectorize.md). **Skipped by LSP** |
| 18 | `gather_prefetch` | `gather_prefetch/` | Prepends a clamped lookahead cache hint to a `for-of` body holding `table[index[i]]` — see [`gather-prefetch.md`](gather-prefetch.md). Runs **after** `auto_vectorize` (the loop shape it reads must be the final one) and **before** `strength_reduce` (which would rewrite an affine `i * 8` into a shift the index classifier does not read, turning a predicted walk into an apparent gather). **Skipped by LSP** |
| 19 | `strength_reduce` | `strength_reduce.rs` | `x * 2^k → x << k` and `x * -(2^k) → -(x << k)` (signed widths only); `x + x*c → x*(c+1)` then folds to a shift. `Div`/`Mod` by `2^k` are deliberately **not** rewritten (signed rounding asymmetry). Runs **after** `auto_vectorize`: a shifted body has no `BitBinary` vector arm, so reducing earlier would de-vectorise the loop. |
| 20 | `slot_class` | `slot_class/` | Final storage-class annotation per local. Runs **last** — see [`slot-class.md`](slot-class.md) |

See [`structural.md`](structural.md) for dce + inline_trivial + uninit_alloc grouped, and the dedicated pages for [`tail-call-tre.md`](tail-call-tre.md), [`licm.md`](licm.md), and [`cse.md`](cse.md).

Passes that rewrite or remove user expressions desync the LSP span index, so `PipelineConfig::for_lsp()` disables them:

- Pre-check: `factory_inline`, `ctor_inline`, `peephole`
- Post-check: `inline_trivial`, `self_tail_call`, `const_fold_cleanup`, `peephole_cleanup`, `licm`, `cse`, `dce`, `auto_vectorize`, `gather_prefetch`, `strength_reduce`
- Also: `safe_field_narrow` (flips `SafeField` to `Field`; LSP wants the source-shaped `?.`)

See [`../pipeline/config.md`](../pipeline/config.md).

## Why the split

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` didn't expose. Inlining must therefore **follow** the safety walkers.

Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against — a walker sees a better HIR to decide on.

## `slot_class` last rationale

Runs last to see the post-inline shape. Otherwise, a local that seemed to escape before inlining could appear clean after — and we'd miss the stack-promote opportunity.

## Transforms that are not in either schedule

Six run directly from `SemaPipeline::orchestrate`, between HIR construction and
the schedules — `synth-destructors`, `prim-bound-dispatch`,
`returns-owned-string`, `upsert-idiom`, `container-acquire`,
`materialize-temps` — because each has an ordering constraint against a
*neighbour* rather than against a half. The last three are the clearest case:
`upsert_idiom` carries a slot index across two calls, and admits a container
only when [`../analyses/slot-preserving.md`](../analyses/slot-preserving.md)
proves those two cannot move the container's geometry. It fuses a container's
lookup + insert into one probe and must
precede `container_acquire`, which is what inserts the key copy at the `put`
site; running first means the `put` that pass sees is already the one inside the
miss arm, so the copy lands on the insert path without either pass moving
anything. `container_acquire` in turn precedes `materialize_temps`, which binds
nested temporaries to names. Ordering the first pair the other way would mean
finding a clone, moving it into a branch, and keeping its release in step — three
chances to be wrong in exchange for nothing.

Being outside a schedule does not put them outside observation: each goes
through `pass_watch::run_step`, which files the same ran / gated / inert verdict
the schedule loop files, so "not observed" never masquerades as "changed
nothing". Their order and its justification:
[`../pipeline/overview.md`](../pipeline/overview.md).

## The tier on a row answers a different question from `Transform::tier`

A row's `PassTier` says what the row may do **at this position**; `Transform::tier`
says whether the pass is **removable**. They coincide across the post-check half,
where every row is optional and nothing verifies after it. They diverge across
the pre-check half, and the divergence is a finding rather than a convenience.

`const_fold`, `peephole` and `array_idioms` are removable — the two differential
guards prove it, and `-O0` drops all three. Their *position* before the checks is
not removable, because `drop_insertion` (mandatory, inside the check block)
decides whether a local needs a `free` from the allocation shape, and
`array_idioms` rewrites exactly that shape.

Moving them past the checks was tried. `drop_insertion` then emits `free(%arr)`
for a heap local while `alloc_routing` routes the same local to an
`alloca [10 x i32]`, and the program frees a frame address
(`arrays/memset_inclusive_range.axle`, exit 127; ledger §0.0.3).

A `Lower` verdict is also a refusal, not only a default: `Transform::is_mandatory`
is derived from `tier()`, and both boundaries that accept a "run without X"
request — `TransformsToggle::try_disable` for a typed caller, `axle_matrix` for
one holding text — reject a mandatory name instead of honouring it. `-O0` and the
attribution tooling therefore cannot reach a configuration in which no reading of
the HIR is correct.

So those rows carry `PassTier::Lower` — the tier that says "may sit before a
verifier" — while remaining `Optimise` in the vocabulary. What the pair records is
a **missing recomputation**: a pass that rewrites the allocation shape must make
the drop decision be redrawn, and nothing can do that yet. What exists instead is
detection: the three rows that move a binding's storage declare
`SemaFact::DropPlan`, `drop_insertion` publishes the fact through its row's
`on_ran`, and the driver clears it. Run one of them after the producer and
`HirProgram::assert_analyses_ran` names the fact in a debug build, instead of the
program dying in one sample out of nine hundred and fifty.

Clearing a fact **before** its producer costs nothing — the producer sets it when
it runs — which is why the three pre-check rows declare it truthfully without
reddening every build. That asymmetry is also why the direction of conservativity
inverts against the kernel's `Changed`: nothing recomputes here, so over-declaring
is a false report rather than a wasted recomputation. `hir_shared/facts.rs` states
it at its `//!`.

### What a row's `Changed` means once it declares a fact

`Changed::Yes` is not "did this pass rewrite anything" — it is "apply my declared
invalidation". For a row whose only declaration is `SemaFact::DropPlan`, the two
readings pull apart hard, and `const_fold` is where it shows.

`const_fold` rewrites arithmetic on nearly every program, so a general verdict
would clear the drop plan on every compilation and report a staleness that never
happened. Its verdict is therefore the narrow one: **`Yes` only when a fold made
an allocation's element count or fill value constant.** That is a `None → Some`
transition on `as_int_literal`, read on the `ArrayRepeat` / `MallocArray` node
either side of the walk of its children — the count is folded while visiting the
child, so the parent is the one place both sides of the change are visible.

Why those two operands and no others: `alloc_routing` reads exactly them
(`const_count`, `byte_replicable_fill_byte`) to pick the tier, and one of the
tiers is `StackAlloca`, which needs no free. Freezing `malloc<T>(2 * 4)` into
`malloc<T>(8)` can move a buffer from the heap to the frame; a drop plan drawn
against the heap then frees a frame address.

Both `const_fold` rows carry the same declaration, because a pass either can
break a fact or cannot and its position does not change that. The pre-check
instance clears a plan that has not been drawn — a statement with no consequence.
The post-check instance is the one that reports.

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — full pipeline, including `upsert_idiom` and the other out-of-schedule transforms
- [`../pipeline/config.md`](../pipeline/config.md) — how LSP disables some passes
- [`escape-promote.md`](escape-promote.md) — escape algorithm in detail
- [`../analyses/decision-journal.md`](../analyses/decision-journal.md) — what `pass_watch` reports, and for which passes
