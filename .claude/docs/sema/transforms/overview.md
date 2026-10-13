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
| 7 | `escape_analyse` | `escape/` | **Stamps** `AllocEscape` on every allocation and closure — the verdict `drop_insertion` reads — and each launch's argument handover. Rewrites nothing; the promotion is the next row |
| 8 | `escape_promote` | `escape/` | Marks non-escaping allocations as stack, arena-promotes scope-only ones (incl. the inlined owned graph) — see [`escape-promote.md`](escape-promote.md) |

See [`arithmetic-folds.md`](arithmetic-folds.md) for const_fold + peephole + abs_idiom grouped.
See [`array-idioms.md`](array-idioms.md) for memset/memcpy recognition.

## Interleaved with safety walkers

These six are rows of the blocking-check schedule (`hir_builder/pipeline/checks_schedule.rs`), not of the transform tables. They are not `TransformsToggle` fields: the check table's rows are gated by `always`, so these six run at every level and no caller can name one out.

| Pass | Module | Position | Role |
|---|---|---|---|
| `param_rc_convention` | `param_rc_convention.rs` | After `ownership`, before `refcount_balance` | Stamps the per-parameter `Shared<T>` calling convention (`Consumes` by default, `Borrows` where proven) on the HIR. `refcount_balance` reads it to skip the co-ownership `RefcountInc` of a `Borrows` slot. |
| `local_nullability` | `local_nullability.rs` | After `ownership`, before `refcount_balance` | Stamps `HirLocal::nullability`, so a local bound from a zeroed `Shared<T>` slot stays `MaybeNull`. **Before** `refcount_balance` and `drop_insertion`, whose inc and dec of one binding must carry the same null guard. |
| `refcount_balance` | `refcount_balance.rs` | After `ownership::check`, before `drop_insertion` | Inserts `RefcountInc` at every alias site of a `HeapShared` binding (`let q = p`, `q = p`, a co-owning store into a field / element, an `EnumCtor` payload, a struct literal field, and a `return` — explicit or the body's tail — of a parameter or a projection, whose caller releases the result as a sole owner; a returned local moves its own count); a plain call argument is a borrow and gets none. Pairs with the per-scope `RefcountDec` emitted by `drop_insertion`. Alias sites inside a value-position block (a `match` arm body `=> { let q = p; q }`) are reached through `visitor::rewrite_value_blocks`, which the bare `walk_stmt_rewrite` skeleton does not enter. |
| `own_arg_temps` | `own_arg_temps.rs` | After `ownership`, before `drop_insertion` | Binds an owned rvalue in **argument position** to a fresh local — a strong `Shared` handed to a `new T(…)` included, the constructor raising a count whose caller's end then has no name — so a value that never became one has a name a release can be filed against: every provenance of sole ownership the drop pass recognises is recognised against a `VariableDecl`'s local, so `sum(make(), 3)` released nothing where `let b = make(); sum(b, 3)` released once. Decides nothing about ownership — the hoisted binding is read by the machinery that already handles the hand-bound form, including its decision *not* to release an argument the callee takes with `own` (a move out of the temp, already withheld). The values named are an owning allocation and a strong `Shared` (whose balance needs both ends named — a co-owning callee raises the count the caller then owes a release for); an `Assign`'s value is skipped, its target already owns it. What a `new T(…)` receives is bound only when it is that strong `Shared`: a constructor takes possession of an owning allocation, so naming a temporary for one would release it a second time, while a function may only borrow. Hoists only when the call (or allocation) **is** the statement's whole expression (a bare expression statement, a `let` initialiser, a `return` operand, or a block's value position — the tail is bound into a local of its own so the argument bindings have a place; a `Unit` tail declines), where the arguments are the first things the statement evaluates: anywhere else the call may be conditional or preceded by operands whose side effects this pass has not proved absent, so it declines — which leaks, as before. |
| `drop_insertion` | `drop_insertion/` | After `refcount_balance`, before `exception_check` | Per-scope cleanup statements at every exit edge, filed against the storage on a one-release ledger — see [`drop-insertion.md`](drop-insertion.md) |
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
| 23 | `ptr_offset` | `ptr_offset.rs` | Folds `(p as i64 + k) as ptr<T>` into one in-bounds byte GEP — `AddrOf(Index { receiver: (p as ptr<i8>), idx: k, check: Waived })` — so codegen emits `getelementptr inbounds i8` where it emitted a `ptrtoint`/`add`/`inttoptr` round trip that destroys provenance. A `Reinterpret` whose integer never came from a pointer (`addr as ptr<T>`) keeps its `inttoptr`, and so does a chain through an integer narrower than a pointer (`p as i32`), whose truncation the GEP would drop. An unsigned narrow offset widens by `zext` (`KnownNonNeg`), the way the addition widened it. Runs last before `slot_class`, carrying no fact. **Skipped by LSP** |
| 24 | `slot_class` | `slot_class/` | Final storage-class annotation per local. Runs **last** — see [`slot-class.md`](slot-class.md) |

See [`structural.md`](structural.md) for dce + inline_trivial + uninit_alloc grouped, and the dedicated pages for [`tail-call-tre.md`](tail-call-tre.md), [`licm.md`](licm.md), and [`cse.md`](cse.md).

Every pass that rewrites or removes user expressions (the pre-check `ctor_inline`, `factory_inline` and `peephole` — `abs_idiom` / `array_idioms` ride its toggle — and the post-check `inline_trivial`, `self_tail_call`, `peephole_cleanup`, `licm`, `cse`, `dce`, `branch_outline`, `auto_vectorize`, `strength_reduce`, `gather_prefetch`, `ptr_offset`) would desync the LSP span index, so `PipelineConfig::for_lsp()` disables all of them ([`../pipeline/config.md`](../pipeline/config.md)). `safe_field_narrow` is disabled there too — it flips a `SafeField` access node to `Field`, and the LSP wants the source-shaped `?.` for hover / semantic tokens. `const_fold` and `const_fold_cleanup` stay on, restricted to declared `const`s (`LetPropagation::ConstOnly`), so a `let` keeps its identifier.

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
                                                                       strength_reduce, ptr_offset, slot_class
                                                                       (last — sees the post-inline
                                                                       shape)
```

## `slot_class` last rationale

Runs last to see the post-inline shape. Otherwise, a local that seemed to escape before inlining could appear clean after — and we'd miss the stack-promote opportunity.

## Transforms that are not in either schedule

Six run directly from `SemaPipeline` (`hir_builder/pipeline/orchestrate.rs`),
between HIR construction and the blocking checks — `synth-destructors`,
`prim-bound-dispatch`, `returns-owned-string`, `upsert-idiom`,
`container-acquire`, `materialize-temps` — and one after them,
`ffi_string_ownership::compute_array_elems`, which upgrades a local
`string[]`'s release once `drop_insertion` has emitted it. Each has an ordering
constraint against a *neighbour* rather than against a half. The last three are the clearest case:
`upsert_idiom` fuses a container's lookup + insert into one probe and must
precede `container_acquire`, which is what inserts the key copy at the `put`
site; running first means the `put` that pass sees is already the one inside the
miss arm, so the copy lands on the insert path without either pass moving
anything. `container_acquire` in turn precedes `materialize_temps`, which binds
nested temporaries to names. Ordering the first pair the other way would mean
finding a clone, moving it into a branch, and keeping its release in step — three
chances to be wrong in exchange for nothing.

Being outside a schedule does not put the six outside observation: each goes
through `pass::watch::run_step`, which files the same ran / gated / inert verdict
the schedule loop files, so "not observed" never masquerades as "changed
nothing". Their order and its justification:
[`../pipeline/overview.md`](../pipeline/overview.md).

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — full pipeline, including `upsert_idiom` and the other out-of-schedule transforms
- [`../pipeline/config.md`](../pipeline/config.md) — how LSP disables some passes
- [`escape-promote.md`](escape-promote.md) — escape algorithm in detail
- [`../analyses/decision-journal.md`](../analyses/decision-journal.md) — what `pass::watch` reports, and for which passes
