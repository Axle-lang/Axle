# Deciders scan — `hir_passes/**` (transforms + schedule)

Scope: `crates/2-sema/axle_sema/src/hir_passes/**` minus `memory/drop_insertion/**`
and `memory/escape/**`, plus `transforms_schedule/` and the pipeline order in
`hir_builder/pipeline/clean_program.rs`. Read-only; conclusions from reading,
no build run.

Pipeline positions referred to below (`clean_program.rs:106-129`):

```
pre_check (param_passing … ctor_inline, escape_analyse, escape_promote)
  → blocking checks (drop_insertion inside)
  → ffi_string_ownership → owned_string_elems → async_lowering → reach
  → post_check (inline_trivial … licm, cse, dce, … slot_class)
  → run_analyses (purity, may_throw, range, relational, … )
```

---

## 1. Fact table

| # | Fact (plain words) | Decider(s) | Carrier | Readers | Duplicates / re-derivations | Risk |
|---|---|---|---|---|---|---|
| F1 | "Can this operand be duplicated / reordered / dropped without the program noticing?" | `HirExpr::is_pure_arith_leaf` (`axle_hir/src/expr/predicates.rs:156`); `is_read_only_expr`; `is_repeatable_operand`; **local re-deciders**: `upsert_idiom/recognise.rs:173` `is_pure`, `own_arg_temps.rs:336` `is_inert`, `auto_vectorize/legality.rs:88` `is_pure_bound`, `licm/invariance.rs:130` `is_hoistable_init` (+ `contains_trapping_div_mod` :136), `licm` `is_hoistable_load` :164 | none (predicate, recomputed) | `inline_trivial/mod.rs:340,363`, `factory_inline/mod.rs:181,255`, `ctor_inline/mod.rs:324,326`, licm, upsert, own_arg_temps, auto_vectorize | **(1)** ≥6 deciders in region, plus out-of-region `hir_analyses/.../fault_lower/write.rs:315`, `hir_builder/expr/mem/array_repeat.rs:263`, `drop_insertion/fields/field_store.rs:391`. Each accepts a different shape set (upsert accepts `Cast`, `is_pure_bound` refuses it; `is_inert` accepts `AddrOf(binding place)`). The three inliners agree (all `is_pure_arith_leaf`) — good. **(5)** `upsert is_pure` ends `_ => false` (safe direction). | S2/S3 today (every local copy is narrower than the canonical one, so the miss is a lost rewrite); S1 the day one is widened independently |
| F2 | "Which bindings does this region write (reassign / address-take)?" | `axle_hir::record_binding_write` (`query/local_collect.rs:250`) used by licm `invariance.rs:41,78` and cse `cse/writes.rs:105`; `slot_class/mutation_visitor.rs:15` (own visitor: deep root through by-value `Field`/`Index`, deep `AddrOf`); `unzeroed_alloc/local_uses.rs:148` (own `match` on `Assign`/`Compound`/`IncDec` + `_ => {}`, deep root via `Binding::read_by`) | none | licm, cse, slot_class stamp, unzeroed_alloc rewrite | **(1)** three answers in-region with **different semantics**: `record_binding_write` ignores `s.f = v` on a by-value struct and `&s.f`; slot_class counts both; unzeroed_alloc counts `s[..]=`/`s.f=` and deep `&`. Out of region, five more: `loop_bounds_hoist/writes.rs:48`, `loop_invariant_divisor.rs:102`, `relational/.../kill.rs:57`, `hir_checks/ownership/mutate.rs:108`, kernel `annotation/written.rs`. **(5)** unzeroed_alloc re-spells `HirExprKind::write()` with `_ => {}` (`local_uses.rs:175-194`): a new store kind added to `writes.rs:69` is invisible to it. | **S1** for unzeroed_alloc (an unseen write to the induction ⇒ buffer left raw); S1-latent for slot_class (a missed write ⇒ `Direct` binding written — codegen refuses with an invariant error, `error/msg/invariants/memory.rs:182`, so in practice an ICE, not a miscompile) |
| F3 | "Does this loop body / statement write memory a hoisted or merged value reads?" | `hir_passes/write_effects.rs:33` `MemoryWriteFinder` — one engine | none | licm `invariance.rs:190,200` (`AddressOf::CountsAsWrite`, pure calls quiet); cse `cse/writes.rs:128` (`AddressOf::Ignored`, every call loud) | Single engine, two configurations — deliberate and documented. **(7)** the two passes gate "a call writes memory" differently: licm consults purity, cse none (`cse/writes.rs:124`). | S3 (cse misses merges licm would allow) |
| F4 | "Is this callee pure and non-throwing?" | `hir_analyses::purity::run` + `may_throw::compute`, **invoked twice**: from `licm/mod.rs:90-91` mid post-check and again in `run_analyses` | `HirProgram::purity`, `may_throw` (program tables) + LICM's cloned snapshot `licm/mod.rs:92-93` | `licm/invariance.rs:259` | **(2)** the first run is taken after `inline_trivial`/`cse`-less shape, and the stamps it writes on the program stay visible to every post-check row after licm (cse, dce, auto_vectorize, …) until `run_analyses` overwrites them. Nothing between reads them today (grep: no `purity`/`may_throw` in cse), so the staleness is latent. | S3 (double cost); S1-latent if a later post-check row starts reading `program.may_throw` |
| F5 | "May this function body be opened / spliced?" | `HirFunction::is_rewritable_body` (`function_methods.rs:172`: not native, not async, not carried, reached) used by `ctor_inline/mod.rs:152`, `factory_inline/mod.rs:133`; `inline_trivial/mod.rs:256` uses its **own** gate `is_native \|\| is_async \|\| kept_out_of_line(f)` | none | the three inliners | **(7)** two gates for one question. `inline_trivial` admits a `carried_body` (and an unreached one); `factory_inline`/`ctor_inline` ignore `kept_out_of_line` (`@inline(never)`, `@heat(cold)`, `split_from`) that `inline_trivial` and `inline_decision.rs:102` honour. | S2 (author's `@inline(never)` overridden on a factory / ctor); S3 |
| F6 | "Does this allocation's container escape?" (asked by ctor_inline for raising ctors) | `ctor_inline/mod.rs:104` → `escape::escaping_allocations` (`escape/escaping_allocations.rs:25`) on the **pre-splice** program; then `escape_analyse` re-decides after splicing (`pre_check.rs:142`) | `HashSet<HirNodeId>` local to the pass | `ctor_inline/mod.rs:364` `keeps_the_call` | **(1)** same engine, two runs on two shapes of the program; the splice decision is taken on a verdict about another program (the pre-splice one). Consumed within the pass, so **(4)** is not hit (ids not renumbered before the read). | S2 (a raising ctor spliced on a pre-splice "does not escape" that the post-splice run reverses — the raising-ctor release then frees per the post-splice verdict; consistent only if the two runs agree) |
| F7 | "Is this `Shared` init an alias (inc owed) or fresh (count already 1)?" | `classify_init` (shared with the dec side, `refcount_balance.rs:229`) | `RcInitSource` verdict | refcount_balance inc side; drop_insertion dec side | Single decider — good. **(5)** the aggregate descent `collect_aggregate_incs` (`refcount_balance.rs:319-336`) is an `else if` chain over kinds: `EnumCtor`, `StructInit`, `Cast`, `Assign`, control flow. A `StructInit` nested inside an `EnumCtor` payload goes to `co_own_operand`, which asks only the operand's own type, not the inner literal's fields. Documented leak direction at :307-310. | S1-candidate (nested aggregate co-own: inc missing ⇒ underflow) — UNVERIFIED, needs a sample |
| F8 | "Which frame field does this release statement free, and how?" | `async_lowering/frame_release.rs:169` `released_slot`, read off the statement drop_insertion chose | `AsyncFrameDrop` / `AsyncFrameArrayDrop` descriptor | `release_nulling`, codegen frame teardown | Single decider, reads the stamp (CONV-001-clean). **(5)** `_ => None` at :223 and :225 over `HirStmtKind`: a new release statement kind becomes "leak on cancel" silently. | S2 (leak on cancel, not double free) |
| F9 | "Slot class: Direct or Alloca?" | `slot_class/mod.rs:45` (last post-check row, `post_check.rs:208`) | `HirParameter/HirLocal::slot_class` via `set_slot_class` (`binding_doors.rs:24,89`) — CONV-040 OK | codegen `functions/bind_params.rs:50`, `stmt/var_decl.rs:45`, `read/local.rs:21` | Derived from F2's slot_class variant, not from `lent_arguments`/`callee_receiver` (`call_resolve.rs:59,91`, whose doc says the slot analysis uses it — it does not). **(2)** `run_analyses` runs after slot_class; an analysis that rewrites (accessor_coalesce `rewrite.rs`, width_stamp) and adds a write to an existing `Direct` binding would invalidate it. **CONV-016**: sets keyed by bare `u32` (`mutation_visitor.rs:16-17`). | S1-latent (ICE via codegen invariant); S3 |
| F10 | "Is this ctor inlinable (straight-line field inits covering every field, leaf owned children)?" | `ctor_inline/mod.rs:124,204,312` | `EligibleCtor` table, per pass | splicer `:371` | `retention` (pre_check `:103`) already stamps what each ctor does with its receiver; ctor_inline does not read it, re-deciding shape on its own. Not the same question (shape vs retention), but both sit on "what does this ctor body do". **(5)** `rhs_is_field_init_ok` `_ => return false` (safe). | S3 |
| F11 | "Does this function return a single owned heap allocation (factory)?" | `factory_inline/mod.rs:132` | `FactoryBody` table | splicer `:220` | Unique. Arity gate `call.args.len() < factory.arity` (`:245`) accepts extra args silently — `inline_trivial` has the same `<` gate (`:337`). | S3 |
| F12 | "Is a trivial body's arg count covered?" | `inline_trivial/mod.rs:337`, `factory_inline/mod.rs:245`, `ctor_inline/mod.rs:389` (`!=`) | — | — | **(7)** two `<`, one `!=`. Harmless after sema arity checks; inconsistency only. | S3 |
| F13 | Pass schedule: "what does this row invalidate?" | `transforms_schedule/pre_check.rs`, `post_check.rs` `destroys:` column | `FactSet` | `check_order` (kernel) | **(2)** every post-check row declares `FactSet::NONE`, including rows that rewrite bodies (`inline_trivial`, `licm`, `cse`, `dce`, `auto_vectorize`, `self_tail_call`). Sound only because every fact read downstream is recomputed by `run_analyses` after the table; the `destroys` column therefore guards nothing in this half, and F4's mid-table stamp is the one fact it would need to name. | S2 (schedule guard is vacuous for post-check) |
| F14 | "Does this `@inline` / cold attribute keep the body out of line?" | `inline_decision.rs:102` `kept_out_of_line` | predicate over attributes | `inline_trivial/mod.rs:256`, inline_decision | Shared, good — but not by factory/ctor inline (see F5). | — |

Codegen side (flag 3): no codegen file in the region's readers re-derives a
purity / leaf / ssa-fit predicate (grep for `is_pure_arith_leaf`,
`is_read_only_expr`, `is_repeatable_operand`, `fits_in_ssa_value`,
`division_cannot_trap` under `crates/3-codegen`: no match). `slot_class` is
read off the field. No CONV-001 finding in this region's facts.

`HirNodeId`-keyed tables (flag 4): the program-level ones
(`tail_call_sites`, `nonneg_values`, `cold_if_arms`, …, `hir_program.rs:164-246`)
are all written in `run_analyses`, after every rewriting row of this region;
the only in-region keyed table (ctor_inline's escaping set) is produced and
consumed inside one pass before any renumbering. No finding.

---

## 2. Ranked consolidation list

| Rank | Single decider it should become | Removes | Guard |
|---|---|---|---|
| 1 | **F2** — one `axle_hir` door over `HirExprKind::write()` answering "written bindings" with an explicit `Depth` (`SlotBytes` = root through by-value projections, `Binding` = bare leaf) and `AddressOf` axis; `record_binding_write` becomes one configuration of it | `unzeroed_alloc/local_uses.rs:148` hand match + `_ =>`; `slot_class/mutation_visitor.rs` (and its bare-`u32` sets); later the five out-of-region copies | a unit test per configuration on `s.f = v`, `&s.f`, `s[i] = v`, a new `ExprWrite` variant breaking compile; a sample where the fill-loop induction is written through a by-value struct field |
| 2 | **F1** — one total classifier on `HirExpr` returning an `OperandEffect` enum (`Inert`, `PureArith`, `ReadOnly`, `MayTrap`, `Acts`), each caller asking for the level it needs | `upsert is_pure`, `own_arg_temps is_inert`, `is_pure_bound`, licm `contains_trapping_*` helpers (out of region: `fault_lower/write.rs:315`, `array_repeat.rs:263`, `field_store.rs:391`) | `#[must_use]`, exhaustive `match` in the classifier (no `_`), a table test per `HirExprKind` family |
| 3 | **F5** — `HirFunction::may_open_at_call_site()` = `is_rewritable_body() && !kept_out_of_line()` | inline_trivial's private gate; the missing `kept_out_of_line` in factory/ctor inline | sample: `@inline(never) fn make()` factory stays a call (`--emit=hir`) |
| 4 | **F7** — push the aggregate descent into the classifier `classify_init` already is, so a nested literal's fields are judged by the same door; or prove the nested case unreachable | the `else if` chain at `refcount_balance.rs:319` | sample `Wrap::Some(Pair { a: s, b: 1 })` with `s : Shared<T>` under `--alloc-stats`, balanced and no underflow |
| 5 | **F4 / F13** — compute purity/may_throw once as a declared fact of the post-check table (a row, not a call inside licm), and have rewriting rows declare that they destroy it; or move licm's snapshot to a local value that never touches `program.purity` | the hidden mid-table program write; the vacuous `destroys: NONE` column | `check_order` test: a post-check row reading `Purity` after a row destroying it is refused |
| 6 | **F8** — exhaustive `match` on `HirStmtKind` in `released_slot`, each non-release kind named | the two `_ => None` | compile break on a new release kind |
| 7 | **F6** — run ctor_inline's escape question through the same row as `escape_analyse` (or stamp the verdict once and let `escape_analyse` refine but never reverse it) | the pre-splice duplicate run | sample: raising ctor whose container escapes only after splicing |
| 8 | **F3 (cse)** — give cse the same purity facts licm has once F4 is a declared fact | the "every call loud" divergence | IR test: pure call between two equal loads merges |

---

## 3. Summary

Facts decided in region: 14. Questions with ≥2 deciders: 6 (F1, F2, F3-gate,
F4, F5, F6). Stale-after-transform: 3 (F4, F9, F13). Codegen re-derivations:
0. `HirNodeId`-keyed stale reads: 0. `_ =>` deciding a fact: 4 (F1 upsert,
F2 unzeroed_alloc, F7 chain, F8). Setter-less stamps: 0 found (slot_class uses
`set_slot_class`).

Top 5 risks:

1. `crates/2-sema/axle_sema/src/hir_passes/memory/unzeroed_alloc/local_uses.rs:175` — own write classifier with `_ => {}`, bypasses `HirExprKind::write()`; S1 when a store kind is added.
2. `crates/2-sema/axle_sema/src/hir_passes/memory/refcount_balance.rs:319` — non-exhaustive aggregate descent for co-own incs; nested literal in an enum payload unverified; S1 candidate.
3. `crates/2-sema/axle_sema/src/hir_passes/memory/slot_class/mutation_visitor.rs:15` — third "written bindings" semantics, bare `u32`, ignores `lent_arguments` despite `call_resolve.rs:57` saying the slot analysis uses it; S1-latent (ICE).
4. `crates/2-sema/axle_sema/src/hir_passes/dispatch/inline_trivial/mod.rs:256` vs `factory_inline/mod.rs:133` / `ctor_inline/mod.rs:152` — two "may this body be opened" gates; `@inline(never)` ignored by two inliners; S2.
5. `crates/2-sema/axle_sema/src/hir_passes/loops/licm/mod.rs:90` — purity/may_throw recomputed and written to the program mid post-check, every post-check row declaring `destroys: NONE`; S1-latent.

---

## Outcome of the consolidation lot (branch passesSingleDeciders)


Status: consolidations 1, 3 and 5 landed; 2 fixed a real bug; 4 and 6 closed without a change (the reason is each row's). Date: 2026-11-18.

The rule: every fact a `hir_passes` pass reads has one decider, in `axle_hir`
(a single exhaustive classifier) or in `axle_sema_kernel` (an engine). A pass
that restates the classification in its own `match` is a second decider.

### 1. The consolidations

| # | Fact | Decider now | Outcome |
|---|---|---|---|
| 1 | which bindings a write reaches | `HirExprKind::write` (what writes) + `ExprWrite::binding(WriteReach)` (which binding, at `Rebinding` / `SlotBytes` / `Rooted` depth), in `axle_hir/src/expr/writes.rs`; the root walk moved to `expr/place_root.rs` | `record_binding_write`, slot_class's `MutationVisitor` and unzeroed_alloc's `BindingMutationFinder` are projections. Probe of the old private answers against the new one, node by node: 0 differences over the 2955 `.axle` files of `tests/` and the stdlib build |
| 2 | which operands an aggregate literal stores | `HirExpr::aggregate_flow` (`Stores` / `Forwards` / `Branching` / `Leaf`) in `axle_hir/src/expr/aggregate_flow.rs` | `refcount_balance::collect_aggregate_incs` is an exhaustive match. The doubted shape (a struct literal as an enum payload) is refused by sema, so it never reaches the pass; the neighbour it exposed was real: a struct literal nested as a field of another got no co-ownership inc and the teardown underflowed the strong count. Fixed, sample `memory/shared_field_of_a_nested_struct_literal_is_co_owned.axle` |
| 3 | may a body be opened at a call site | `HirFunction::is_kept_out_of_line` (the author's veto) + `may_be_copied_into_call_site` / `may_be_spliced_into_call_site` in `axle_hir/src/program/model/function_inline_gate.rs` | `factory_inline` and `ctor_inline` never read the veto: a factory declared `@inline(never)` was spliced. **Two doors, not one:** a single gate was probed and rejected, because `inline_trivial` admits carried stdlib bodies (a pure expression, no drop decision) and 11766 such callee checks over the corpus would have been refused; the allocation splicers must refuse them |
| 4 | `licm` recomputes `purity` / `may_throw` | the analyses themselves (`hir_analyses::purity::run`, `may_throw::compute`) | Not a private copy: the pass calls the one engine. The recompute is required: `run_analyses` is the official stamp and runs after the post-check schedule, and the inliners ahead of `licm` change both facts. The analyses table expresses `requires` only inside its own phase, so there is nothing to declare. `branch_outline` takes the same snapshot for the same reason. Left as is |
| 5 | frame-field release | exhaustive `HirStmtKind` match in `async_lowering/frame_release.rs` | two `_ => None` and a third on the frame receiver removed |
| 6 | `cse/writes.rs` "no purity facts, every call counts" | none | Not changed: purity is stamped by `licm`'s own snapshot, and nothing orders a fresh stamp before `cse`; reading a possibly stale `MemoryEffect::None` across a call is the unsound direction. The cost of the refusal is a missed merge |

### 2. Scan of the passes the first audit did not open

Method: every `_ =>` arm in a `match` over `.kind` / an lvalue, outside tests,
under `hir_passes/` (128 hits), then judged by the direction the wildcard
errs. The three shapes that matter:

| Shape of the wildcard | Verdict |
|---|---|
| a recogniser (`_ => None` / `_ => false` after the idiom's own variants) | safe direction: a new variant is refused. Kept |
| a visitor hook (`_ => {}` followed by `walk_hir_*`) | children are still visited; only the node's own handling is skipped. Kept |
| a classification read as a fact (`_ => {}` meaning "does not write / declare / release") | a second decider. Listed below |

Findings still open (none is a miscompile today; each is one decider short):

| Where | Fact | Why it is not fixed here |
|---|---|---|
| `loops/licm/invariance.rs` `Collector`, `loops/gather_prefetch/declared.rs` `DeclaredScan` | "which locals does this subtree declare": `VariableDecl` only in one, `VariableDecl` + `for-of` in the other; match-arm, catch and closure binders are in neither | no decider exists in `axle_hir` yet (`HirPattern::bound_locals` covers patterns only). Both are safe today because the shapes they gate (`is_hoistable_init`, `recognise::Scan`) never enter a match arm or a `try`; a binder classifier is the right fix, and a probe over the corpus is the guard |
| `memory/payload_binder_move.rs` `LeavingLocals` | "which locals leave this body" | belongs to the ownership decision centre (`2026-11-17-ownership-decision-centre.md`), owned by another change |
| `memory/param_rc_convention.rs` `StablePlace::of` | `_ => Computed` | conservative by design (non-dominating); kept |
| `numeric/peephole.rs:339`, `memory/materialize_temps.rs:268` | `_ => {}` in a rewrite that then walks | visitor-hook shape; kept |

The `refcount_balance` neighbour is the cautionary case for the table's last
row: the else-if chain had the *same* invisible "stores nothing" default as a
wildcard, and the bug was one nesting level down.

## Closing verdicts, 2026-11-18

| Finding | Verdict |
|---|---|
| "which locals a subtree declares": `licm` `Collector` and `gather_prefetch` `DeclaredScan`, each partial (no `match` arm, `catch` or, for licm, `for-of` binder) | one classifier, `HirBlock::bound_locals` (`axle_hir/src/query/binders.rs`), naming every binder form; both passes read it, `DeclaredScan` deleted. Guard: `axle_sema/tests/bound_locals.rs`, every local a `compile_pass` body reads is bound by it |
| the `@inline(never)` veto honoured by `ctor_inline` had no test | the source refuses an annotation on a constructor (`refuse_orphan_annotations`), so the door is held on the HIR: `test_run_constructor_kept_out_of_line_is_not_spliced`, seen red with the door disabled |
