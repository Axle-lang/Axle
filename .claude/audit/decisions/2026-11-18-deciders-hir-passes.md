# Deciders scan — `hir_passes/**` (transforms + schedule)

> Last review: 2026-11-29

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
| F1 | "Can this operand be duplicated / reordered / dropped without the program noticing?" | `HirExpr::is_pure_arith_leaf` (`axle_hir/src/expr/predicates.rs:192`); `HirExpr::is_duplicable_operand` (`axle_hir/src/expr/evaluation.rs:128`); `is_repeatable_operand`; **local re-deciders**: `upsert_idiom/recognise.rs:173` `is_pure`, `memory/own_arg_temps.rs:289` `is_inert`, `auto_vectorize/legality.rs:120` `is_pure_bound`, `licm/invariance.rs:120` `is_hoistable_init`, `licm/load_hoist.rs:18` `contains_trapping_load` | none (predicate, recomputed) | `inline_trivial/mod.rs:264,363`, `factory_inline/shape.rs:187` (through `is_duplicable_operand`), `ctor_inline/mod.rs:327`, licm, upsert, own_arg_temps, auto_vectorize | **(1)** ≥6 deciders in region, plus out-of-region `hir_analyses/bounds/relational/fault/fault_lower/write.rs:316` `is_pure`, `hir_builder/expr/mem/array_repeat.rs:263`, `drop_insertion/fields/field_store.rs:391` (the last two not re-verified). Each accepts a different shape set (upsert accepts `Cast`, `is_pure_bound` refuses it; `is_inert` accepts `AddrOf(binding place)`). The inliners all reach `is_pure_arith_leaf`, factory_inline through `is_duplicable_operand` — good. **(5)** `upsert is_pure` ends `_ => false` (safe direction; not re-verified). | S2/S3 today (every local copy is narrower than the canonical one, so the miss is a lost rewrite); S1 the day one is widened independently |
| F2 | "Which bindings does this region write (reassign / address-take)?" | `HirExprKind::write()` + `ExprWrite::binding(WriteReach)` (`axle_hir/src/expr/writes.rs:75`); `record_binding_write` (`axle_hir/src/query/local_collect.rs:284`) is their `Rebinding` projection | none | licm `invariance.rs`, cse `cse/writes.rs`, slot_class `mutation_visitor.rs` (`SlotBytes`), unzeroed_alloc `local_uses.rs` (`Rooted`) — all projections of one decider | Out-of-region binding-write scans not re-verified: `loop_bounds_hoist/writes.rs:48`, `loop_invariant_divisor.rs:102`, `relational/.../kill.rs:57`, `hir_checks/ownership/mutate.rs` (reads `lent_arguments`), kernel `annotation/written.rs` (UNVERIFIED) | UNVERIFIED for the out-of-region readers |
| F3 | "Does this loop body / statement write memory a hoisted or merged value reads?" | `hir_passes/write_effects.rs:33` `MemoryWriteFinder` — one engine | none | licm `invariance.rs:190,200` (`AddressOf::CountsAsWrite`, pure calls quiet); cse `cse/writes.rs:128` (`AddressOf::Ignored`, every call loud) | Single engine, two configurations — deliberate and documented. **(7)** the two passes gate "a call writes memory" differently: licm consults purity, cse none (`cse/writes.rs:124`). | S3 (cse misses merges licm would allow) |
| F4 | "Is this callee pure and non-throwing?" | `hir_analyses::purity::run` + `may_throw::compute`, **invoked twice**: from `licm/mod.rs:100-101` mid post-check and again in `run_analyses` | `HirProgram::purity`, `may_throw` (program tables) + LICM's cloned snapshot in `licm/mod.rs` `run` | `licm/invariance.rs:259` | **(2)** the first run is taken after `inline_trivial`/`cse`-less shape, and the stamps it writes on the program stay visible to every post-check row after licm (cse, dce, auto_vectorize, …) until `run_analyses` overwrites them. Nothing between reads them today (grep: no `purity`/`may_throw` in cse), so the staleness is latent. | S3 (double cost); S1-latent if a later post-check row starts reading `program.may_throw` |
| F6 | "Does this allocation's container escape?" (asked by ctor_inline for raising ctors) | `ctor_inline/mod.rs:113` → `escape::escaping_allocations` (`escape/escaping_allocations.rs:25`) on the **pre-splice** program; then `escape_analyse` re-decides after splicing (`pre_check.rs:142`) | `HashSet<HirNodeId>` local to the pass | `ctor_inline/mod.rs:365` `keeps_the_call` | **(1)** same engine, two runs on two shapes of the program; the splice decision is taken on a verdict about another program (the pre-splice one). Consumed within the pass, so **(4)** is not hit (ids not renumbered before the read). | S2 (a raising ctor spliced on a pre-splice "does not escape" that the post-splice run reverses — the raising-ctor release then frees per the post-splice verdict; consistent only if the two runs agree) |
| F7 | "Is this `Shared` init an alias (inc owed) or fresh (count already 1)?" | `classify_init` (shared with the dec side, `refcount_balance.rs:229`) | `RcInitSource` verdict | refcount_balance inc side; drop_insertion dec side | Single decider — good. The aggregate descent `collect_aggregate_incs` (`refcount_balance.rs:332`) is now an exhaustive match on `AggregateFlow` (`axle_hir/src/expr/aggregate_flow.rs`). The nested-literal neighbour that the descent missed is fixed, guarded by `tests/samples/compile_pass/memory/shared_field_of_a_nested_struct_literal_is_co_owned.axle`. | none (closed) |
| F8 | "Which frame field does this release statement free, and how?" | `concurrency/async_lowering/frame_release.rs` `released_slot`, read off the statement drop_insertion chose | `AsyncFrameDrop` / `AsyncFrameArrayDrop` descriptor | `release_nulling`, codegen frame teardown | Single decider, reads the stamp (CONV-001-clean). The file now holds an exhaustive `HirStmtKind` match with no `_ =>` arm, so a new release statement kind breaks the build. | none (closed) |
| F9 | "Slot class: Direct or Alloca?" | `slot_class/mod.rs` `annotate_function` (last post-check row, `post_check.rs:223`) | `HirParameter/HirLocal::slot_class` via `set_slot_class` (`binding_doors.rs:24,89`) — CONV-040 OK | codegen `functions/bind_params.rs:50`, `stmt/var_decl.rs:45`, `read/local.rs:21` | Derived from F2's `SlotBytes` projection, not from `lent_arguments`/`callee_receiver` (`axle_hir/src/program/query/call_resolve.rs:59,91`; the slot analysis does not read them). **(2)** `run_analyses` runs after slot_class; an analysis that rewrites (accessor_coalesce `rewrite.rs`, width_stamp) and adds a write to an existing `Direct` binding would invalidate it. The mutated sets are typed (`ParamId` / `LocalId`). | S1-latent (ICE via codegen invariant); S3 |
| F10 | "Is this ctor inlinable (straight-line field inits covering every field, leaf owned children)?" | `ctor_inline/mod.rs:125` (`compute_eligible`), `:327` | `EligibleCtor` table (`mod.rs:67`), per pass | `Splicer` (`mod.rs:335`) | `retention` (pre_check `:103`) already stamps what each ctor does with its receiver; ctor_inline does not read it, re-deciding shape on its own. Not the same question (shape vs retention), but both sit on "what does this ctor body do". **(5)** `rhs_is_field_init_ok` `_ => return false` (safe). | S3 |
| F11 | "Does this function return a single owned heap allocation (factory)?" | `factory_inline/shape.rs:111` (`may_be_spliced_into_call_site`) | `FactoryBody` table | splicer in `factory_inline` | Unique. Arity gate `args.len() < self.arity` (`shape.rs:142`) accepts extra args silently — `inline_trivial` has the same `<` gate (`inline_trivial/mod.rs:336`). | S3 |
| F12 | "Is a trivial body's arg count covered?" | `inline_trivial/mod.rs:336`, `factory_inline/shape.rs:142`, `ctor_inline/mod.rs:390` (`!=`) | — | — | **(7)** two `<`, one `!=`. Harmless after sema arity checks; inconsistency only. | S3 |
| F13 | Pass schedule: "what does this row invalidate?" | `transforms_schedule/pre_check.rs`, `post_check.rs` `destroys:` column | `FactSet` | `check_order` (kernel) | **(2)** every post-check row declares `FactSet::NONE`, including rows that rewrite bodies (`inline_trivial`, `licm`, `cse`, `dce`, `auto_vectorize`, `self_tail_call`). Sound only because every fact read downstream is recomputed by `run_analyses` after the table; the `destroys` column therefore guards nothing in this half, and F4's mid-table stamp is the one fact it would need to name. | S2 (schedule guard is vacuous for post-check) |
| F14 | "Does this `@inline` / cold attribute keep the body out of line?" | `HirFunction::is_kept_out_of_line` (`axle_hir/src/program/model/function_inline_gate.rs`) | predicate over attributes and `split_from` | the two gates in `function_inline_gate.rs` (`may_be_copied_into_call_site`, `may_be_spliced_into_call_site`), `inline_decision.rs` | Shared by every inliner (factory and ctor inline read it). | — |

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
| 2 | **F1** — one total classifier on `HirExpr` returning an `OperandEffect` enum (`Inert`, `PureArith`, `ReadOnly`, `MayTrap`, `Acts`), each caller asking for the level it needs | `upsert is_pure`, `own_arg_temps is_inert`, `is_pure_bound`, licm `contains_trapping_*` helpers (out of region: `fault_lower/write.rs:315`, `array_repeat.rs:263`, `field_store.rs:391`) | `#[must_use]`, exhaustive `match` in the classifier (no `_`), a table test per `HirExprKind` family |
| 5 | **F4 / F13** — compute purity/may_throw once as a declared fact of the post-check table (a row, not a call inside licm), and have rewriting rows declare that they destroy it; or move licm's snapshot to a local value that never touches `program.purity` | the hidden mid-table program write; the vacuous `destroys: NONE` column | `check_order` test: a post-check row reading `Purity` after a row destroying it is refused |
| 7 | **F6** — run ctor_inline's escape question through the same row as `escape_analyse` (or stamp the verdict once and let `escape_analyse` refine but never reverse it) | the pre-splice duplicate run | sample: raising ctor whose container escapes only after splicing |

---

## 3. Summary

Facts decided in region: 13 after the 2026-11-29 review (F5 closed; the 2026-11-18
count was 14). Questions with ≥2 deciders: 4 (F1, F3-gate, F4, F6), F2 now projects
one decider. Stale-after-transform: 3 (F4, F9, F13). Codegen re-derivations:
0. `HirNodeId`-keyed stale reads: 0. `_ =>` deciding a fact: 1 (F1 upsert); the
F2, F7 and F8 wildcards were removed. Setter-less stamps: 0 found (slot_class uses
`set_slot_class`).

Open risks at the 2026-11-29 review (the 2026-11-18 top five are closed or superseded; see the Outcome section):

1. `crates/2-sema/axle_sema/src/hir_passes/loops/licm/mod.rs:100` — purity/may_throw recomputed and written to the program mid post-check, every post-check row declaring `destroys: NONE`; S1-latent. Ledger: needs ledger.
2. `crates/2-sema/axle_sema/src/hir_passes/dispatch/ctor_inline/mod.rs:365` — the pre-splice escape verdict; ledger §901.
3. The one-classifier gap for operand effects (ranked 2): ledger §900.

---

## Outcome of the consolidation lot (branch passesSingleDeciders)


Status: consolidations 1, 3 and 5 landed; 2 fixed a real bug; 4 and 6 closed without a change (the reason is each row's). Date: 2026-11-18.

The rule: every fact a `hir_passes` pass reads has one decider, in `axle_hir`
(a single exhaustive classifier) or in `axle_sema_kernel` (an engine). A pass
that restates the classification in its own `match` is a second decider.

### 1. The consolidations

| # | Fact | Decider now | Outcome |
|---|---|---|---|
| 4 | `licm` recomputes `purity` / `may_throw` | the analyses themselves (`hir_analyses::purity::run`, `may_throw::compute`) | Not a private copy: the pass calls the one engine. The recompute is required: `run_analyses` is the official stamp and runs after the post-check schedule, and the inliners ahead of `licm` change both facts. The analyses table expresses `requires` only inside its own phase, so there is nothing to declare. `branch_outline` takes the same snapshot for the same reason. Left as is |
| 6 | `cse/writes.rs` "no purity facts, every call counts" | none | Not changed: purity is stamped by `licm`'s own snapshot, and nothing orders a fresh stamp before `cse`; reading a possibly stale `MemoryEffect::None` across a call is the unsound direction. The cost of the refusal is a missed merge |

Rejected alternative (kept): a single may-be-opened gate was probed and refused. `inline_trivial` admits carried stdlib bodies (a pure expression, no drop decision), and about 11766 such callee checks over the corpus would have been refused. The allocation splicers (`factory_inline`, `ctor_inline`) must refuse them, so the two doors stay.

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
| `memory/payload_binder_move.rs` `LeavingLocals` | "which locals leave this body" | belongs to the ownership decision centre (`.claude/audit/decisions/2026-11-17-ownership-decision-centre.md`), owned by another change |
| `memory/materialize_temps.rs:268`, `numeric/peephole.rs:197,254,344` | `_ => {}` in a rewrite that then walks | visitor-hook shape; kept |

Closed since the scan: the "which locals does this subtree declare" finding (`licm` `Collector`, `gather_prefetch` `DeclaredScan`, now `DeclaredScan` is gone and both read `HirBlock::locals_bound_within`, `axle_hir/src/query/binders.rs:26`, guarded by `crates/2-sema/axle_sema/src/tests/bound_locals.rs`), and the `StablePlace::of` `_ => Computed` row (no `StablePlace` remains in the tree).

The `refcount_balance` neighbour is the cautionary case for the table's last
row: the else-if chain had the *same* invisible "stores nothing" default as a
wildcard, and the bug was one nesting level down.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| One total classifier for "can this operand be duplicated, reordered or dropped" (ranked 2): at least six local deciders (`upsert_idiom/recognise.rs`, `own_arg_temps.rs`, `auto_vectorize/legality.rs`, `licm/invariance.rs`) accept different shape sets | Not started | `crates/0-base/axle_hir/src/expr/predicates.rs` (a new `OperandEffect` classifier) | §900 |
| `licm` recomputes `purity` / `may_throw` and writes them to the program mid post-check, while every post-check row declares `destroys: NONE` (ranked 5) | Not started | `crates/2-sema/axle_sema/src/hir_passes/loops/licm/mod.rs`, `transforms_schedule/post_check.rs` | needs ledger (§449 is `loop_bounds_hoist`, a different subject) |
| `ctor_inline` decides on a pre-splice escape verdict that `escape_analyse` may reverse after the splice (ranked 7) | Not started | `crates/2-sema/axle_sema/src/hir_passes/dispatch/ctor_inline/mod.rs` | §901 |
