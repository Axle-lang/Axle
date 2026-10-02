# Transforms — pre-check vs post-check

Driver: `hir_passes::transforms_schedule::{run_pre_check, run_post_check}`, called either side of the blocking checks by `SemaPipeline`. The two halves are schedule tables run by `axle_sema_kernel::pass::Pipeline` — the row order is the authored order (pinned by unit tests), the `requires` column encodes the intra-half dependencies (`self_tail_call` after `inline_trivial`, `cse` after `licm`, `dce` after both, …) and is validated by `Pipeline::try_new` in every build profile. A combined test-only `run` (= `run_pre_check` + `run_post_check`, `#[cfg(test)]` in `hir_passes/pipeline.rs`) exists for fixtures that have no checks to interleave. Toggle via `TransformsToggle` (each field is a row's `gate`); presets via `PipelineConfig` ([`../pipeline/config.md`](../pipeline/config.md)).

## Pre-check transforms (before safety walkers)

| Order | Pass | Module | Role |
|---|---|---|---|
| 1 | `const_fold` | `const_fold.rs` | Fold pure literal arithmetic (`2 + 3` → `5`, `!true` → `false`) |
| 2 | `peephole` | `peephole.rs` | Expression-level rewrites — `x + 0`, `x * 1`, `x == x`, etc. |
| 3 | `abs_idiom` | `abs_idiom.rs` | Statement-pair — recognises `if x<0 { x = -x }` as `abs(x)` |
| 4 | `array_idioms` | `array_idioms/` | `for i { a[i] = c }` → `HirStmtKind::ArrayFill`; `for i { dst[i] = src[i] }` → `ArrayCopy` |
| 5 | `factory_inline` | `factory_inline/` | Splices a factory's returned allocation in at its `let x = f(args)` site, so `escape_promote` sees an allocation instead of a call it cannot look through. **Skipped by LSP** |
| 6 | `ctor_inline` | `ctor_inline/` | Splices a synth-only-dtor owned container's ctor in at its `let p = new C(...)` site (`self` → local receiver) so `escape_promote` can arena-promote the owned children — see [`escape-promote.md`](escape-promote.md). **Skipped by LSP** |
| 7 | `escape_analyse` | `escape/` | **Stamps** `AllocEscape` on every allocation and closure — the verdict `drop_insertion` reads. Rewrites nothing; the promotion is the next row |
| 8 | `escape_promote` | `escape/` | Marks non-escaping allocations as stack, arena-promotes scope-only ones (incl. the inlined owned graph) — see [`escape-promote.md`](escape-promote.md) |

See [`arithmetic-folds.md`](arithmetic-folds.md) for const_fold + peephole + abs_idiom grouped.
See [`array-idioms.md`](array-idioms.md) for memset/memcpy recognition.

## Interleaved with safety walkers

These six are rows of the blocking-check schedule (`hir_builder/pipeline/checks_schedule.rs`), not of the transform tables. They are not `TransformsToggle` fields: the check table's rows are gated by `always`, so these six run at every level and no caller can name one out.

| Pass | Module | Position | Role |
|---|---|---|---|
| `param_rc_convention` | `param_rc_convention.rs` | After `ownership`, before `refcount_balance` | Stamps the per-parameter `Shared<T>` calling convention (`Consumes` by default, `Borrows` where proven) on the HIR. `refcount_balance` reads it to skip the co-ownership `RefcountInc` of a `Borrows` slot. |
| `local_nullability` | `local_nullability.rs` | After `ownership`, before `refcount_balance` | Stamps `HirLocal::nullability`, so a local bound from a zeroed `Shared<T>` slot stays `MaybeNull`. **Before** `refcount_balance` and `drop_insertion`, whose inc and dec of one binding must carry the same null guard. |
| `refcount_balance` | `refcount_balance.rs` | After `ownership::check`, before `drop_insertion` | Inserts `RefcountInc` at every alias site of a `HeapShared` binding (`let q = p`, `q = p`, arg passed to a `HeapShared` parameter). Pairs with the per-scope `RefcountDec` emitted by `drop_insertion`. Alias sites inside a value-position block (a `match` arm body `=> { let q = p; q }`) are reached through `visitor::rewrite_value_blocks`, which the bare `walk_stmt_rewrite` skeleton does not enter. |
| `own_arg_temps` | `own_arg_temps.rs` | After `ownership`, before `drop_insertion` | Binds an owned rvalue in **argument position** to a fresh local, so a value that never became one has a name a release can be filed against: every provenance of sole ownership the drop pass recognises is recognised against a `VariableDecl`'s local, so `sum(make(), 3)` released nothing where `let b = make(); sum(b, 3)` released once. Decides nothing about ownership — the hoisted binding is read by the machinery that already handles the hand-bound form, including its decision *not* to release an argument the callee takes with `own` (a move out of the temp, already withheld). Hoists only when the call **is** the statement's whole expression (a bare expression statement, a `let` initialiser, a `return` operand), where the arguments are the first things the statement evaluates: anywhere else the call may be conditional or preceded by operands whose side effects this pass has not proved absent, so it declines — which leaks, as before. |
| `drop_insertion` | `drop_insertion/` | After `refcount_balance`, before `exception_check` | Per-binding classification emitting `RefcountDec` (an expr) / `Free` / `FreeArray` / `DropArray` (tier-aware: `libc::free` vs `__axle_runtime_huge_free`) / `StringFree` / `MutexDestroy` / `StackDtor` / `DropOwnedObject` (dtor-then-`libc::free` for an owned heap object — the `try_unwrap` recovery) / `WeakDec` cleanup statements at every exit edge of each scope (fall-through, `Return`, `Throw`, `Break`, `Continue`) and at each `defer` flush. **One backing, one release**: every single-owner cleanup is filed against the *storage* rather than the binding that names it, in the kernel's `axle_sema_kernel::ownership::ReleaseLedger`. A re-bind (`let b = a`) and a field projection parked in a local (`let old = obj.buf`) each merge two names onto one backing, and a second filing is **refused** instead of created — so the six single-owner shapes (dynamic `T[]`, headerless buffer, `Weak<T>` slot, handle registry index, owning enum value, stack object's destructor) share one collapse rule rather than one registry and one pairwise test each. A **reassignment** is the opposite operation and has its own: `a = c` moves the one name it names, and every other name that reached `a`'s previous backing keeps reaching it — `b` still holds that buffer's address in machine terms. The release does not travel with the name: it passes to a name still reaching the old backing and is registered in *that* name's declaring block, or the backing is abandoned and leaks. Two refusals keep the successor from becoming a second release — the reclaim before the store stands down when the release was handed on (it would free the buffer *early*, under a name that reads it below the store), and a release the author writes by hand follows the **name**, read off the ledger's name-keyed index rather than its per-backing one. A backing carries an `Origin` besides, and a claim on one nobody vouched for is refused rather than granted: a name minted for a value this body did not obtain — a call handing back a field of its receiver — reaches a backing nothing else names, and a ledger that granted the first claim on any unclaimed backing freed the object's own buffer in its caller. The four ways a binding can fail to own what it names — moved out, released by hand, consumed by an `own ↔ Shared` transition, or a stdlib handle whose registry index the body read out as a bare `i64` (`inp.rawHandle()`, after which the index has a holder no name in the HIR reaches — releasing the slot under it is what a recycled index then reads through) — are **withholdings** recorded before the walk, each carrying its reason, so a producer whose discipline is exactly-*balanced* rather than exactly-*once* (`HeapShared<T>`, whose aliases `refcount_balance` balances one-for-one) keeps its dec through a move and drops it only through a genuine consumption. `HeapShared` is deliberately off the ledger for that reason. Origin collapse additionally merges aliases through a shared `OriginMap`. The walker is the pair `driver.rs` (the pass driver: every program-level fact computed once under a shared borrow, then one mutable pass over the bodies) and `walker.rs` (the per-function state that pass threads, and the block walk that keeps the scope stack balanced); the steps it takes, and the question each one asks, are the submodules `drop_insertion/mod.rs`'s `//!` lists. Two of them carry the reclaim: `field_store.rs` with `field_plan.rs` for owned **fields**, `local_reclaim.rs` for owned **locals**. A store into a field ends one generation of the place and begins the next, and `field_store` decides the generation it ends, on the function's one ledger and in one order: a local still reading it (`let old = self.buf`) is offered the release, owed at that local's own block; otherwise, when `field_plan` proves the field single-owner, the old value is released right before the store with the destructor's own `FreeArray` / `DropObject` / `FreeString` shape (`synth_dtor::field_cleanup`) — so `StringBuilder._reserve`'s `self.data = bigger` frees the old buffer at the store; otherwise it is left alone, the ledger holding the `Decline` that says why. `field_plan`'s eligibility is whole-program and solved before any body is rewritten: a standalone-class single-owner slot, never aliased out anywhere, every store moving a unique owner in — any doubt leaks, never double-frees. Inside a **constructor** a field's first store displaces nothing (the slot holds what `zero_init` left), so a store releases only when an earlier store to the same field sits in the body's own statement list — which covers a field initialiser the constructor assigns over. At an eligible `s = V` reassignment of an owned single-owner local it prepends `mk_dec_stmt(s)` — the identical origin-aware cleanup (`DropArray` header/tier-correct, not a bare `Free`) the local gets at scope exit — freeing the superseded buffer. Eligibility is a flow-insensitive **floor** (`local_reclaim::eligible_reassigned_locals`): a reclaimable owned type, a fresh-alloc initialiser, reassigned, never moved/aliased out, every assigned value a direct fresh allocation; the move predicates are shared with `field_plan` through `axle_hir_facts::ownership::reclaim`. A **flow-sensitive** refinement (`local_flow` + the `local_cfg` HIR→CFG bridge) adds the sites the floor's "never aliased anywhere" gate misses — a local aliased early (`let a = s`) but freshly reassigned since uniquely owns its later values — by solving a per-slot `Unique ⊑ Bottom ⊑ Aliased` lattice with the kernel worklist engine `axle_sema_kernel::dataflow::solve_forward` over the body's CFG (linear / `if` / `while` / nested blocks; bails to the floor on any other control flow or a candidate inside intra-expression control flow), reclaiming at each store where the slot is `Unique` entering it (keyed by the assignment's node id, `flow_extra_sites`). The order is by how much each state *forbids*, so `Unique` is the lattice ⊥ and climbing means losing the right to reclaim; the in-state at a store is read back through `dataflow::arriving_at`, the solve's own merge, and a solve that does not converge yields no site at all (`Solved::trusted` hands back a fixpoint and nothing else). Both statement-position (`s = V;`) and tail-position (`if { s = V }`, `{ …; s = V }`) reassignments are reclaimed. It also stamps each raising site's own unwind edge via `stamp_throwing_calls`: for every throwing `Call`, **every ctor-invoking allocation expression** (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc`) **and every `Await` / `AwaitTimeout`** (they poll for a coroutine/thread throw after the runtime consume), the raising node carries the owned-local cleanups active at that site — on its `CallEffect` for a call, on its `UnwindEdge` for the rest; codegen re-emits them on the no-enclosing-try unwind edge. Value-position blocks (a `match` arm body `=> { let s = …; s.n }`) are reached through `visitor::rewrite_value_blocks` and rewritten as their own scope, so an owning binding declared inside one is cleaned up: a scalar (`is_returnable_pod`) tail result frees every owning binding in the arm (a copy cannot alias freed storage), an owning tail result is kept alive (ownership transfers out) — the same hoist as the `Return` path. |
| `return_widening` | `return_widening.rs` | After `return_type::check` | Widens narrow return expressions to the declared return type once it has been validated. |

## Post-check transforms (after safety walkers)

| Order | Pass | Module | Role |
|---|---|---|---|
| 9 | `inline_trivial` | `inline_trivial/` | Substitutes small pure callees inline. **Skipped by LSP** |
| 10 | `self_tail_call` | `self_tail_call/` | Tail-recursion → `while(true)` loop — see [`tail-call-tre.md`](tail-call-tre.md). **Skipped by LSP** |
| 11 | `const_fold_cleanup` | `const_fold.rs` | The pre-check catalogue, run again: `inline_trivial` substitutes an argument for its parameter verbatim, so it manufactures `x + 0` / `2 + 3` after `const_fold` and `peephole` have had their turn. |
| 12 | `peephole_cleanup` | `peephole.rs` | Idem — folds the identities the inliner exposed. Runs **before** the `scalar_signedness` analysis: the three-way fold (`peephole/three_way.rs`) synthesises `CmpBinary` nodes with a `Default` signedness for that analysis to stamp — a cross-table edge, held by a positional test in `whole_order`. |
| 13 | `safe_field_narrow` | `safe_field_narrow.rs` | `obj?.field` → `obj.field` when the receiver's static type is a non-null pointer wrapper (`HeapOwned`/`HeapShared`/`HeapWeak`/`Borrow`/`ArenaRef`, via `HirType::is_nonnull_pointer`) — the null guard is dead, so codegen emits the flat field load instead of the alloca + three-block null-check. Rewrites only the access node's kind; the `Nullable(inner)` result type is kept (a safe superset). Runs after `inline_trivial` (sees inlined receivers). **Skipped by LSP** |
| 14 | `licm` | `licm/` | Hoists loop-invariant scalar `let`s into the pre-header — see [`licm.md`](licm.md). **Skipped by LSP** |
| 15 | `cse` | `cse/` | Folds a repeated pure-arithmetic subexpression into one temporary — see [`cse.md`](cse.md). **Skipped by LSP** |
| 16 | `dce` | `dce.rs` | Drops unused `let` bindings + unreachable statements. **Skipped by LSP** |
| 17 | `branch_outline` | `branch_outline/` | Moves the heavy branch of a small function — a growth path's allocation and copy loop after its fits-already guard — into `<name>$tail`, which `inline_decision` keeps out of line (`InlineHint::Never`), so every caller folds the test and not the loop — see [`branch-outline.md`](branch-outline.md). After `dce`, so the region it measures is final. **Skipped by LSP** |
| 18 | `uninit_alloc` | `uninit_alloc/` | Skips calloc zero-fill when `let arr = T[N]` is fully overwritten — codegen swaps for `malloc` |
| 19 | `monotonic_break` | `monotonic_break/` | Rewrites `for { if !flag { … flag = true on cond … } }` as `for { if flag break; … }`, for `for-of` and for a C-style `for` whose header owns its induction — see [`monotonic-break.md`](monotonic-break.md) |
| 20 | `auto_vectorize` | `auto_vectorize/` | Affine element-wise loops → SIMD main loop + scalar tail — see [`../../simd/auto-vectorize.md`](../../simd/auto-vectorize.md). **Skipped by LSP** |
| 21 | `gather_prefetch` | `gather_prefetch/` | Prepends a clamped-lookahead `Prefetch` to a loop body holding `table[index[i]]` — see [`gather-prefetch.md`](gather-prefetch.md). Runs **after** `auto_vectorize` (the loop shape it reads must be the final one) and **before** `strength_reduce` (`i * 8` reduced to `i << 3` is an affine index wearing a shape the classifier does not read). |
| 22 | `strength_reduce` | `strength_reduce.rs` | `x * 2^k → x << k` and `x * -(2^k) → -(x << k)` (signed widths only); `x + x*c → x*(c+1)` then folds to a shift. `Div`/`Mod` by `2^k` are rewritten to `x >>> k` / `x & (2^k − 1)` **only** on a dividend proven ≥ 0 (a non-negative literal, or a local in the per-body non-negativity set shared with `hir_analyses::index_signedness`): for a non-negative dividend the signed round-toward-zero rule and the logical shift agree, and with no proof the `Div`/`Mod` is left standing. Runs **after** `auto_vectorize`: a shifted body has no `BitBinary` vector arm, so reducing earlier would de-vectorise the loop. |
| 23 | `slot_class` | `slot_class/` | Final storage-class annotation per local. Runs **last** — see [`slot-class.md`](slot-class.md) |

See [`structural.md`](structural.md) for dce + inline_trivial + uninit_alloc grouped, and the dedicated pages for [`tail-call-tre.md`](tail-call-tre.md), [`licm.md`](licm.md), and [`cse.md`](cse.md).

Every pass that rewrites or removes user expressions (the pre-check `ctor_inline`, `factory_inline` and `peephole`, and the post-check `inline_trivial`, `self_tail_call`, `const_fold_cleanup`, `peephole_cleanup`, `licm`, `cse`, `dce`, `branch_outline`, `auto_vectorize`, `strength_reduce`, `gather_prefetch`) would desync the LSP span index, so `PipelineConfig::for_lsp()` disables all of them ([`../pipeline/config.md`](../pipeline/config.md)). `safe_field_narrow` is disabled there too — it flips a `SafeField` access node to `Field`, and the LSP wants the source-shaped `?.` for hover / semantic tokens.

## Why the split

The trivial inliner can substitute a body that surfaces consume / borrow patterns the original `Call` didn't expose. Inlining must therefore **follow** the safety walkers.

Folding and escape promotion **precede** because they only narrow value shapes the walkers analyse against — a walker sees a better HIR to decide on. That is also why the promotion cannot be optional: an optional rewrite the walkers read would make a diagnostic depend on the optimisation level. The escape *fact* is a separate row (`escape_analyse`) that stamps `AllocEscape` and rewrites nothing.

```
  pre-check transforms          blocking checks (safety walkers)         post-check transforms
  only NARROW value shapes  ──▶ decide on what the user actually  ──▶    may surface new shapes
  the walkers analyse against   wrote — ownership / exception /         the walkers never saw
                                 flow / … (checks_schedule.rs)
        │                               │                                       │
   const_fold, peephole,          ownership::check (E0281…),          inline_trivial (substitutes
   abs_idiom, array_idioms,       own_arg_temps, param_rc_convention, a callee body — may expose
   factory_inline, ctor_inline,   refcount_balance, drop_insertion,   consume/borrow the Call hid),
   escape_analyse, escape_promote exception_check…                    self_tail_call, licm, cse, dce,
                                                                       branch_outline,
                                                                       auto_vectorize, gather_prefetch,
                                                                       strength_reduce, slot_class
                                                                       (last — sees the post-inline
                                                                       shape)
```

## `slot_class` last rationale

Runs last to see the post-inline shape. Otherwise, a local that seemed to escape before inlining could appear clean after — and we'd miss the stack-promote opportunity.

## Transforms that are not in either schedule

Six run directly from `SemaPipeline::orchestrate`, between HIR construction and
the schedules — `synth-destructors`, `prim-bound-dispatch`,
`returns-owned-string`, `upsert-idiom`, `container-acquire`,
`materialize-temps` — because each has an ordering constraint against a
*neighbour* rather than against a half. The last three are the clearest case:
`upsert_idiom` fuses a container's lookup + insert into one probe and must
precede `container_acquire`, which is what inserts the key copy at the `put`
site; running first means the `put` that pass sees is already the one inside the
miss arm, so the copy lands on the insert path without either pass moving
anything. `container_acquire` in turn precedes `materialize_temps`, which binds
nested temporaries to names. Ordering the first pair the other way would mean
finding a clone, moving it into a branch, and keeping its release in step — three
chances to be wrong in exchange for nothing.

Being outside a schedule does not put them outside observation: each goes
through `pass::watch::run_step`, which files the same ran / gated / inert verdict
the schedule loop files, so "not observed" never masquerades as "changed
nothing". Their order and its justification:
[`../pipeline/overview.md`](../pipeline/overview.md).

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — full pipeline, including `upsert_idiom` and the other out-of-schedule transforms
- [`../pipeline/config.md`](../pipeline/config.md) — how LSP disables some passes
- [`escape-promote.md`](escape-promote.md) — escape algorithm in detail
- [`../analyses/decision-journal.md`](../analyses/decision-journal.md) — what `pass::watch` reports, and for which passes
