# `axle_sema` — module inventory and the pipeline as executed

A factual inventory of the crate: every module, its size, and the stage of the
pipeline it belongs to. It exists so a question about *where* a decision is
taken, or *how many* decisions there are, is answered by lookup rather than by a
tree walk. [`pipeline/overview.md`](pipeline/overview.md) explains why the order
is what it is; this page states what the order *is*, counted.

Two properties this page is written to expose, because neither is visible from
any single file:

- **The directory taxonomy and the phase taxonomy are different partitions.**
  Three source directories (`hir_checks`, `hir_passes`, `hir_analyses`) supply
  the rows of four pass tables plus ten hand-placed steps, and no directory maps
  onto one table.
- **A table row is not a unit of work.** Rows range from 60 lines
  (`buf_count`) to 12 555 lines and 53 files (`relational`), and a row's
  internal order is described by no table.

## Volumetrics

529 `.rs` files, 156 409 lines, of which ~24 % sit in inline `#[cfg(test)]`
modules and dedicated test files.

| Directory | Lines | Files | Role |
|---|---:|---:|---|
| `hir_analyses/` | 47 115 | 157 | Derive-and-stamp passes. Supplies the 53-row analyses table. |
| `hir_builder/` | 43 078 | 170 | AST → HIR lowering, id tables, stdlib synthesis, generic instantiation, **and** the pipeline orchestrator. |
| `hir_passes/` | 40 112 | 97 | HIR-rewriting passes. Supplies the two transform tables, five rows of the check table, one row of the analyses table, and four hand-placed steps. |
| `hir_checks/` | 10 722 | 36 | Diagnostic-only walkers. Supplies 14 rows of the check table and 2 post-analyses steps. |
| `tests/` (in `src/`) | 5 776 | 24 | Crate-internal integration tests, incl. `invariants.rs`. |
| `error/` | 2 792 | 21 | `SemanticError`, `ErrorCode`, the `msg::*` factories (CONV-008). |
| `pretty/` | 2 117 | 7 | `pretty_type` (CONV-009) + the HIR dump. |
| `hir_shared/` | 2 098 | 10 | Facts several phases read (ownership, reclaim, string, unwind sites). |
| `assignability/` | 974 | 2 | The assignability relation, shared by lowering and the checks. |
| `tests/` (crate root) | 1 550 | 4 | `invariants.rs`, `samples.rs`, `generics.rs`, `node_id_uniqueness.rs`. |

The ten largest single files (production + inline tests):

| Lines | File |
|---:|---|
| 1 942 | `hir_passes/drop_insertion/mod.rs` |
| 1 328 | `hir_analyses/ffi_string_ownership/mod.rs` |
| 1 222 | `hir_passes/licm/mod.rs` |
| 1 179 | `hir_passes/escape/tests.rs` |
| 1 111 | `hir_analyses/loop_arena_scope/mod.rs` |
| 1 084 | `hir_passes/async_lowering/mod.rs` |
| 1 060 | `hir_passes/auto_vectorize/emit.rs` |
| 1 043 | `hir_passes/peephole.rs` |
| 998 | `hir_analyses/param_ref_attrs.rs` |
| 982 | `hir_analyses/ctor_init.rs` |

Every one is within CONV-017 when measured as the watchdog measures it
(production lines above the first inline test module, plus the organic
allowlist).

## The pipeline as executed

Sixteen stages, in the order `SemaPipeline::run_recovering` runs them. The
**Ordered by** column is what decides the position of the steps inside a stage: a
kernel `Pipeline` validates its rows' edges and tiers in every build profile, and
`whole_order` re-reads the four tables as one sequence for the rules that are
global; *hand* means the position is a statement in a Rust function body, checked
by nothing but `check_pass_is_scheduled.sh`, which rejects an eleventh.

| # | Stage | Steps | Ordered by | Timed |
|---:|---|---:|---|:-:|
| 0 | `lower_all_crates` — prelude/import synthesis, name registration, body lowering | per-crate loop | hand (`pipeline/front.rs`) | ✅ `register-names` |
| 1 | `freeze` — id tables frozen, node-id watermark published | 1 | hand | ✅ |
| 2 | `synth_dtor::run` | 1 | hand | ✅ |
| 3 | `prim_bound_dispatch::run` | 1 | hand | ✅ |
| 4 | `stamp_crate_symbols` (workspace only) | 1 | hand | ✅ |
| 5 | pre-check transforms | 6 | `Pipeline` (`transforms_schedule::pre_check_schedule`) | ✅ per row |
| 6 | `returns_owned_string::compute` | 1 | hand | ✅ |
| 7 | `upsert_idiom::run` | 1 | hand | ✅ |
| 8 | `container_acquire::run` | 1 | hand | ✅ |
| 9 | `materialize_temps::run` | 1 | hand | ✅ |
| 10 | blocking checks + interleaved transforms | 19 | `Pipeline` (`checks_schedule`) | ✅ per row |
| 11 | `ffi_string_ownership::compute` | 1 | hand | ❌ |
| 12 | `ffi_string_ownership::compute_array_elems` | 1 | hand | ❌ |
| 13 | `async_lowering::run` | 1 | hand | ❌ |
| 14 | post-check transforms | 13 | `Pipeline` (`transforms_schedule::post_check_schedule`) | ✅ per row |
| 15 | analyses | 53 | `Pipeline` (`hir_analyses::schedule`) | ✅ per row |
| 16 | `assert_invariants` (debug) then `value_trait_use` + `trait_field_gate` | 3 | hand | ❌ |

Stages 11–13 and 16 do not appear in `axle build --verbose`; they are the four
steps of the pipeline with no timing row.

### Stage 10 — blocking checks (19 rows)

14 diagnostic-only checks and 5 HIR-rewriting transforms, interleaved:

```
ownership · ⟂param_rc_convention · ⟂refcount_balance · ⟂field_reclaim
⟂drop_insertion · exception_check · flow · ctor_field_init · return_type
⟂return_widening · range_check · double_await · async_check · closeable_check
closure_capture · trait_conformance · type_circuit · unsupported_features
main_present(gated)
```

`⟂` marks a rewriting transform. `drop_insertion` both rewrites and pushes
errors. `main_present` is the one gated row (`require_main && !is_stdlib_module`).

### Stage 15 — analyses (53 rows)

```
may_throw · tail_call · call_effects · purity · termination · cold_fn
arena_usage · nofree · ctor_init · zero_init · loop_shape · alloc_routing
loop_arena_scope · trip_count · loop_unroll · len_source · buf_count
index_signedness · scalar_signedness · div_guard · range · bounds_dom
bounds_redundancy · template_body · realloc_idiom · relational
accessor_shape · fault_lower · positive_range · loop_invariant_divisor
main_signature · tail_expr · param_abi_attrs · param_ref_attrs
load_abi_attrs · inline_decision · subclass_closure · trait_dispatch_rows
thread_locality · trait_box_synth · trait_impl_closure · rtti_layout
field_inline · field_layout · shared_weak_usage · loop_bounds_hoist
intrinsic_lowering · address_taken · nonneg_params · length_narrowing
malloc_check_downgrade · assume_utility · hash_key_usage
```

Three rows rewrite the HIR rather than only stamping it — `realloc_idiom` (whose
body lives in `hir_passes`), `fault_lower`, and `trait_box_synth` — and are built
from `RewritePass` so they declare what they destroy; all three answer
`FactSet::NONE`, each for a reason written at its row. The other fifty are a
`StampPass`, whose set is empty by construction and has nothing to declare.

Eighteen rows carry `optional(…)` and are skipped at `-O0`. Flipping an
`AnalysesRun` bit is *not* what decides that: four bitless rows are mandatory
(`len_source`, `buf_count`, `trait_box_synth`, `address_taken`), each for a
different reason, and `len_source` is the one that had to be found by running the
programs.

`relational` is one row and 12 555 lines across 53 files, with its own internal
sub-pass order held in code rather than in a table. On the `spinning_cube`
example (5 831 lines of Axle across 2 crates) it accounts for **89.3 ms of the
104.7 ms analyses phase and 54 % of total sema time**.

### Where a diagnostic can come from

Four distinct places, which is why "does this program compile" is not answered by
`hir_checks` alone:

1. **During lowering** (`hir_builder`) — E0293/E0294 bounds stamps, E0030 trait
   contract, E0719/E0728 verb mismatch, E0707 raw pointer outside `unsafe`.
2. **The blocking-check table** — the 14 `hir_checks` rows.
3. **From a rewriting transform** — `drop_insertion` and `async_lowering` both
   push `SemanticError`s.
4. **After the analyses** — `value_trait_use` (E0605), `trait_field_gate`
   (E0709), which need `trait_dispatch_rows`.

A malformed pass table is itself reported as a diagnostic
(`SemanticError::pass_schedule_invalid`, via `hir_shared::schedule_report`)
rather than run out of order — per table at construction, and once per process
across all four (`hir_builder::pipeline::whole_order`).

## Kernel mechanism

`axle_sema_kernel::pass` offers one driver, `pass::Pipeline`, and all four tables
ride it: declared order, `requires` / `provides` / `forbids` validation, the two
`PassTier` rules, gating on the context *and the sink so far*, per-row timing,
`on_ran`, a `PassObserver`, driver-applied invalidation, and `run_to_fixpoint`.

**Invalidation** is live, over one fact. `Inv` is
`hir_shared::facts::FactSet`, and `SemaFact::DropPlan` carries what has actually
gone stale: the scope-exit cleanups match the allocations they were chosen for.
`drop_insertion` publishes it through its row's `on_ran`; the three rows that
move where a binding's storage lives (`escape_promote`, `ctor_inline`,
`array_idioms`) declare it destroyed; the driver applies. Run one of them after
the producer and `assert_analyses_ran` names the fact instead of the program
freeing a frame address (ledger §0.0.3).

The domain grows one incident at a time, which is deliberate — the direction of
conservativity inverts here. Applying an invalidation *clears*, it does not
recompute, so over-declaring is not a wasted recomputation as it is in the
kernel: it is a false report on a correct pipeline. `hir_shared/facts.rs` states
that at its `//!`. `const_fold` declares the fact too, on a verdict narrow
enough to be useful: `fold_program` answers `Changed::Yes` only when a fold made
an allocation's count or fill constant — a `None → Some` transition on
`as_int_literal`, read either side of the child walk. Any other fold arms
nothing, and declaring it would have cleared the bit on every compilation. On the
current corpus the post-check instance never freezes a count, so the hazard is
real in principle and absent in practice — and now reported the day it is not.

**What the floor found when the analyses joined it.** `len_source` documented
itself as safe to skip — "a redundant header load where a constant was available,
never a dropped guard" — and it was not: skipped, an access reaches codegen with
no usable length source and codegen emits *no bounds guard at all*.
`optimize/frontier/bounds_empty_array_index_zero_traps.axle` read slot 0 of a
zero-length buffer and exited 0 instead of trapping. The differential caught it
on the first run; the comment now says the opposite of what it said, which is the
point of writing the claim down where the verdict is made.

**Cross-phase edges** remain unexpressed: the four tables are still four
`Pipeline`s, so `alloc_routing` after the `uninit_alloc` transform, `trip_count`
after `auto_vectorize` and `realloc_idiom` after `drop_insertion` are prose in a
row comment rather than `provides` edges. Their *order* is nonetheless checked as
one sequence — `hir_builder::pipeline::whole_order` concatenates the four tables'
`OrderSpec`s once per process, which is the scope at which the two tier rules
mean anything.

The tier is claimed only by the fifteen transforms (`Transform::tier`), where two
differential guards hold it to its word. The 53 analyses rows are all `Lower`,
which is the migration-neutral answer: nothing has proved any of them removable,
and claiming otherwise wrongly is a `-O0` that miscompiles.

## Observability

Two tiers, per [`analyses/decision-journal.md`](analyses/decision-journal.md):

- **`Profiler`** (`axle build --verbose`) — one row per scheduled pass plus the
  hand-placed steps that carry a `timed(...)` call. Four steps carry none
  (stages 11–13, 16).
- **`pass_watch::observer`** — a decision-field fingerprint before and after
  every row of every table, reported into the decision journal as
  "ran / changed nothing / gated out". It sees only scheduled rows, so the
  ten hand-placed steps are outside it.

`AnalysesRun` carries 37 bits, 30 of which `HirProgram::assert_analyses_ran`
requires in debug builds. The eight it does not are not thereby optional —
`address_taken` has no assertion and keeps an indirectly-called function off
`fastcc` — which is why "is the bit asserted" is no more a tier heuristic than
"does the row have a bit". Five are set by hand inside a pass body rather than through a
schedule row's `flips =` hook: `ffi_string_ownership`, `returns_owned_string`
(both outside any schedule), `accessor_shape`, `class_invariants`,
`realloc_idiom`.

`drop_plan` is not a "did it run" marker like the rest: it is the one
fact a rewrite can *clear*. It reads false at the end of sema exactly when a row
that declared `SemaFact::DropPlan` ran after `drop_insertion` drew the plan, and
the assertion says so rather than leaving the program to free a frame address.

## What the level controls

`-O` governs two pipelines, as a monotone chain over both:

| level | HIR transforms | LLVM IR passes |
|---|---|---|
| `-O0` | only the `PassTier::Lower` ones | none |
| `-O1` *(default)* | all fifteen | none |
| `-O2` / `-O3` | all fifteen | `-O2` / `-O3` |

`OptLevel::enables_hir_transforms()` is the floor switch, threaded through
`AnalyzeOptions::run_optional_passes` → `LowerCtx` → `PipelineConfig`. Before
it existed the level reached codegen only, so no configuration ran fewer HIR
rewrites and "is an optimisation responsible for this" had no way to be asked.

`AnalyzeOptions::disabled_transforms` remains, for attribution rather than for a
level: it names *individual* passes to drop. Its callers are the `axle_mcp`
`axle_matrix` tool and the diagnostics differential.

The analyses honour the floor too: 18 of the 53 rows carry `optional(…)` and are
skipped at `-O0`, each because its own comment states the conservative default
its absent stamp leaves behind. On `spinning_cube` that takes sema from 64 ms to
39 ms — `relational` alone is 20 ms of it — which matters less for speed than for
what the instrument can answer: a floor that still ran the bounds-elision
analyses could not bisect a bug one of them caused.

The 35 that stay mandatory include three whose "no `AnalysesRun` bit" reads like
optionality and is not: `buf_count` prunes a stale count whose survival
*un-guards* an overrun, `trait_box_synth` materialises the dispatch rows a
primitive coerced to a trait needs, and `address_taken` is what keeps an
indirectly-called function off `fastcc`. `len_source` joined them the hard way —
see below.

The floor is held by two differential guards, both over the real corpus:

| Guard | Compares | Cost |
|---|---|---|
| `axle_sema/tests/transform_independence.rs` | diagnostics as `(code, span)` pairs, full set vs floor | ~30 s |
| `axle_cli`'s `opt_floor_equivalence` | exit code + stdout of 950 runnable samples, `-O0` vs `-O1` | ~35 s |

The second is what found ledger §0.0.4 on its first run: thirteen samples behaved
differently, and eleven of them because an owned class local left on the heap gets
no destructor.

## Naming shapes in the tree

Both Rust module layouts are in use, deliberately mixed and worth knowing when
searching: `foo/mod.rs` (the majority) and `foo.rs` + `foo/` sibling
(`bounds_dom.rs` + `bounds_dom/sig.rs`, `peephole.rs` + `peephole/narrow.rs`,
`relational/cfg.rs` + `relational/cfg/`, `len_source.rs` + `len_source/tests.rs`,
`buf_count.rs` + `buf_count/tests.rs`, `relational/whole_program.rs` + dir).
A search for `mod.rs` under a pass directory therefore does not always find its
entry point.

## Full tree

Line counts include inline test modules; `[test]` marks a file that is entirely
tests (skipped by the line-length watchdog).

```
src/
  lib.rs                                          75
  assignability/                               974  (2 fichiers)
    mod.rs                                       672
    rules.rs                                     302
  error/                                      2792  (21 fichiers)
    code.rs                                      467
    diag.rs                                      219
    mod.rs                                        22
    msg/                                      2084  (18 fichiers)
      access.rs                                  154
      arith.rs                                    86
      async_rules.rs                              49
      bounds.rs                                   25
      concurrency.rs                              99
      exception.rs                                97
      flow.rs                                    282
      globals.rs                                  19
      internal.rs                                159
      memory.rs                                   27
      mod.rs                                      23
      name.rs                                    215
      oop.rs                                     179
      ownership.rs                                76
      pattern.rs                                  56
      simd.rs                                    122
      types.rs                                   272
      unsupported.rs                             144
  hir_analyses/                              47115  (157 fichiers)
    address_taken.rs                             337
    arena_usage.rs                               104
    bounds_dom.rs                                877
    buf_count.rs                                  60
    call_effects.rs                              251
    call_graph.rs                                209
    cold_fn.rs                                   532
    ctor_init.rs                                 982
    div_facts.rs                                 210
    div_guard.rs                                 565
    enumerated_calls.rs                          259
    field_layout.rs                              428
    hash_key_usage.rs                            170
    inline_decision.rs                           398
    inline_expansion.rs                           96
    intrinsic_lowering.rs                        106
    len_source.rs                                205
    length_narrowing.rs                           96
    load_abi_attrs.rs                            323
    loop_invariant_divisor.rs                    406
    loop_shape.rs                                206
    main_signature.rs                             65
    malloc_check_downgrade.rs                     88
    may_throw.rs                                 692
    mod.rs                                       108
    mul_induction.rs                             485
    nofree.rs                                    519
    nonneg_facts.rs                              314
    nonneg_params.rs                             551
    param_abi_attrs.rs                           575
    param_ref_attrs.rs                           998
    pass_watch.rs                                184
    positive_range.rs                            306
    purity.rs                                    475
    return_summary.rs                            254
    returns_owned_string.rs                      298
    rtti_layout.rs                               344
    scalar_signedness.rs                         133
    schedule.rs                                  578
    shared_weak_usage.rs                         201
    subclass_closure.rs                          113
    tail_call.rs                                 214
    tail_expr.rs                                  78
    template_body.rs                             165
    trait_box_synth.rs                            61
    trait_dispatch_rows.rs                       242
    trait_impl_closure.rs                         99
    trip_count.rs                                295
    zero_init.rs                                 217
    alloc_routing/                            1125  (3 fichiers)
      mod.rs                                     221
      strategy.rs                                532
      tests.rs                                   372  [test]
    assume_utility/                            798  (2 fichiers)
      mod.rs                                     740
      narrow.rs                                   58
    bounds_dom/                                435  (1 fichiers)
      sig.rs                                     435
    bounds_redundancy/                        1144  (5 fichiers)
      access.rs                                  175
      mod.rs                                     307
      scan.rs                                    363
      spine.rs                                   129
      scan/                                    170  (1 fichiers)
        tests.rs                                 170  [test]
    buf_count/                                 170  (1 fichiers)
      tests.rs                                   170  [test]
    ffi_string_ownership/                     2185  (4 fichiers)
      facts.rs                                   255
      mod.rs                                    1328
      array_elems/                             602  (2 fichiers)
        disqualify.rs                            350
        mod.rs                                   252
    field_inline/                              655  (3 fichiers)
      gate.rs                                    177
      mod.rs                                     159
      scan.rs                                    319
    index_signedness/                          692  (3 fichiers)
      mod.rs                                      62
      nonneg.rs                                  461
      stamp.rs                                   169
    len_source/                                175  (1 fichiers)
      tests.rs                                   175  [test]
    loop_arena_scope/                         1359  (2 fichiers)
      checker.rs                                 248
      mod.rs                                    1111
    loop_bounds_hoist/                        1755  (7 fichiers)
      bound_invariance.rs                        254
      forof.rs                                   165
      keys.rs                                    175
      mod.rs                                     115
      scan.rs                                    566
      verdict.rs                                 126
      whileloop.rs                               354
    loop_unroll/                              1912  (7 fichiers)
      mod.rs                                     384
      nested.rs                                  156
      random_access.rs                           615
      scatter_index.rs                           265
      small_unroll.rs                             85
      strided.rs                                 231
      vector_main.rs                             176
    range/                                    3528  (8 fichiers)
      carry.rs                                   230
      env.rs                                     541
      eval.rs                                    645
      eval_pure.rs                               342
      interp.rs                                  549
      mod.rs                                     926
      place.rs                                   102
      tyrange.rs                                 193
    relational/                              12555  (53 fichiers)
      accessor_stamp.rs                           86
      cfg.rs                                     391
      cfg_types.rs                               176
      class_invariant.rs                          74
      consume.rs                                 149
      decompose.rs                               567
      external_write.rs                           89
      extract.rs                                 561
      fault_stamp.rs                             176
      fault_summary.rs                           105
      field_mutation.rs                          126
      flow.rs                                    395
      grow.rs                                    346
      grow_precondition.rs                       369
      interface.rs                               285
      invariant.rs                               482
      invariant_solve.rs                         160
      mod.rs                                     422
      nonneg.rs                                  335
      place_inv.rs                                28
      positivity.rs                              274
      positivity_discharge.rs                    245
      positivity_local.rs                        318
      read_solved.rs                             197
      record.rs                                  104
      seed.rs                                    108
      size_ctx.rs                                395
      terms.rs                                   299
      trace.rs                                   289
      ty_facts.rs                                144
      units.rs                                   201
      whole_program.rs                           420
      width_stamp.rs                             239
      cfg/                                     836  (6 fichiers)
        expr.rs                                  179
        queries.rs                               132
        shape.rs                                 101
        stmt.rs                                  156
        tests.rs                                 152  [test]
        wire.rs                                  116
      fault_lower/                            1510  (7 fichiers)
        guard.rs                                 174
        kill.rs                                  123
        mod.rs                                   308
        recognise.rs                             357
        route.rs                                 168
        splice.rs                                 78
        write.rs                                 302
      interproc_fault/                         470  (2 fichiers)
        call_site.rs                             171
        mod.rs                                   299
      size_effect/                             680  (2 fichiers)
        derive.rs                                381
        mod.rs                                   299
      whole_program/                           504  (3 fichiers)
        keys.rs                                  129
        propose.rs                               259
        sites.rs                                 116
    termination/                              1327  (5 fichiers)
      call_edges.rs                               62
      counted_for.rs                             244
      loop_class.rs                               80
      mod.rs                                     430
      tests.rs                                   511  [test]
    thread_locality/                          1828  (3 fichiers)
      mod.rs                                     740
      seed.rs                                    372
      stamp.rs                                   716
  hir_builder/                               43078  (170 fichiers)
    declaration_visitor.rs                        93
    exports.rs                                    88
    mod.rs                                       351
    null_propagate.rs                            291
    null_scope.rs                                170
    scope.rs                                     325
    synthesis.rs                                 513
    type_propagate.rs                            193
    type_scope.rs                                162
    bounds/                                   1731  (4 fichiers)
      infer.rs                                   458
      mod.rs                                     526
      propagate.rs                               382
      scope.rs                                   365
    ctx/                                      1203  (5 fichiers)
      callable.rs                                 96
      function_ctx.rs                            145
      lower_ctx.rs                               772
      mod.rs                                      27
      snapshot.rs                                163
    expr/                                    17365  (72 fichiers)
      mod.rs                                     389
      tests.rs                                   317  [test]
      access_grp/                             1286  (4 fichiers)
        access.rs                                490
        lvalue.rs                                543
        mod.rs                                     8
        pointer_ops.rs                           245
      assignment/                             1221  (4 fichiers)
        classify.rs                               55
        mod.rs                                   677
        narrowing.rs                              85
        rmw.rs                                   404
      binary/                                 1160  (6 fichiers)
        arith.rs                                 396
        bit.rs                                   205
        cmp.rs                                   235
        logic.rs                                 108
        mod.rs                                     7
        range.rs                                 209
      coerce/                                 1378  (4 fichiers)
        mod.rs                                     8
        string_concat.rs                         359
        type_ops.rs                              849
        unary.rs                                 162
      ctrl/                                   2722  (7 fichiers)
        catch_expr.rs                            302
        lambda.rs                                526
        lambda_capture.rs                        185
        match_type.rs                            213
        mod.rs                                   213
        match_expr/                           1283  (2 fichiers)
          mod.rs                                 693
          pattern_lower.rs                       590
      dispatch/                               5807  (33 fichiers)
        calls_tests.rs                           608  [test]
        concurrency.rs                           263
        mod.rs                                    10
        calls/                                4926  (30 fichiers)
          async_call.rs                          111
          enum_ctor.rs                           132
          free_function.rs                       513
          lambda_args.rs                         232
          method.rs                              411
          mod.rs                                  44
          primitives.rs                          129
          resolution.rs                          149
          return_ty.rs                           127
          safe_method.rs                          49
          safe_nav.rs                            128
          shared_call.rs                          88
          signature.rs                           318
          static_call.rs                         172
          struct_receiver.rs                      34
          task_methods.rs                         94
          trait_dispatch.rs                      169
          trait_fallback.rs                      126
          unchecked_index.rs                     172
          weak_call.rs                            39
          trait_box/                           583  (2 fichiers)
            mod.rs                               262
            synth.rs                             321
          vector_builtins/                    1106  (8 fichiers)
            blend.rs                              68
            helpers.rs                           110
            lane.rs                              113
            mask.rs                               99
            memory.rs                             40
            mod.rs                               413
            shape.rs                             181
            splat.rs                              82
      leaves/                                 1095  (5 fichiers)
        identifier.rs                            299
        literals.rs                              258
        mod.rs                                     8
        scoped_path.rs                           429
        self_expr.rs                             101
      mem/                                    1990  (7 fichiers)
        allocation.rs                            338
        allocation_tests.rs                      205  [test]
        array_concat.rs                          344
        collections.rs                           751
        ctor_check.rs                            164
        mod.rs                                    14
        owning_array.rs                          174
    function/                                 1487  (8 fichiers)
      builder.rs                                 437
      declared.rs                                 41
      fp_mode.rs                                  41
      lower_param.rs                              60
      mod.rs                                     697
      throws.rs                                   19
      trait_methods.rs                           138
      upsert_role.rs                              54
    int_eval/                                  430  (2 fichiers)
      limits.rs                                  117
      mod.rs                                     313
    passes/                                   2891  (9 fichiers)
      field_layouts.rs                           244
      global_const_eval.rs                       537
      inheritance_check.rs                       269
      lower_decls.rs                             578
      mod.rs                                     214
      preregister_ids.rs                         413
      preregister_signatures.rs                  302
      use_tree.rs                                266
      xcrate.rs                                   68
    pipeline/                                 1165  (6 fichiers)
      checks_schedule.rs                         306
      front.rs                                   199
      mod.rs                                      14
      orchestrate.rs                             440
      support.rs                                  41
      whole_order.rs                             165
    stdlib_class/                             7161  (27 fichiers)
      body_remap.rs                              171
      free_function.rs                           211
      generic_template.rs                        259
      mod.rs                                     188
      native_fn.rs                               212
      register.rs                                536
      register_methods.rs                        103
      synthesize.rs                              707
      synthesize_trait.rs                        221
      type_ref.rs                                485
      instantiate/                            4068  (17 fichiers)
        args.rs                                  126
        body_subst.rs                             90
        bounds.rs                                297
        element_ownership.rs                     262
        element_reclaim.rs                       433
        free_fn.rs                               125
        match_type_fold.rs                       123
        method_clone.rs                          316
        mint.rs                                  104
        mod.rs                                   571
        queries.rs                                73
        subst.rs                                 464
        table_rebuild.rs                          75
        when_materialise.rs                      105
        fuse_entries/                          904  (3 fichiers)
          mod.rs                                 350
          rewrite.rs                             379
          verify.rs                              175
    stmt/                                     2261  (9 fichiers)
      block.rs                                   205
      exceptions.rs                              371
      if_stmt.rs                                 117
      loops.rs                                   416
      misc.rs                                    279
      mod.rs                                     267
      release_slot.rs                            133
      return_stmt.rs                             104
      var_decl.rs                                369
    synth_dtor/                               1064  (2 fichiers)
      field_cleanup.rs                           174
      mod.rs                                     890
    tables/                                    587  (2 fichiers)
      mod.rs                                     456
      signatures.rs                              131
    type_def/                                 2809  (10 fichiers)
      alias.rs                                    19
      class.rs                                   432
      enum_.rs                                   455
      layout.rs                                   72
      mod.rs                                     297
      struct_.rs                                 113
      trait_def.rs                               289
      trait_default.rs                           714
      trait_default_value.rs                     261
      when_methods.rs                            157
    types/                                    1066  (5 fichiers)
      mod.rs                                     274
      named_refs.rs                              121
      names.rs                                   141
      resolve_ctx.rs                             258
      tests.rs                                   272  [test]
    util/                                      205  (2 fichiers)
      mod.rs                                       5
      root_binding.rs                            200
  hir_checks/                                10722  (36 fichiers)
    async_check.rs                               725
    closeable_check.rs                           567
    closure_capture.rs                           174
    ctor_field_init.rs                           447
    double_await.rs                              784
    exception_check.rs                           596
    harness.rs                                    27
    main_present.rs                              123
    mod.rs                                        68
    range_check.rs                               230
    return_type.rs                               292
    trait_conformance.rs                         740
    trait_field_gate.rs                           94
    type_circuit.rs                              177
    unsupported_features.rs                      325
    value_trait_use.rs                           112
    zero_init_owner.rs                           147
    flow/                                     2351  (7 fichiers)
      bare_return.rs                              89
      bool_condition.rs                          216
      break_continue.rs                          353
      mod.rs                                     120
      reachable_return.rs                        394
      definite_assignment/                    1179  (2 fichiers)
        collect.rs                               294
        mod.rs                                   885
    ownership/                                2743  (12 fichiers)
      borrow_escape.rs                           534
      mod.rs                                     108
      mutate.rs                                  160
      receiver_mut.rs                            149
      flow/                                   1792  (8 fichiers)
        diagnostics.rs                           160
        mod.rs                                   502
        state.rs                                 209
        tracker.rs                                76
        walk/                                  845  (4 fichiers)
          branches.rs                            137
          expr.rs                                416
          mod.rs                                  94
          stmt.rs                                198
  hir_passes/                                40112  (97 fichiers)
    abs_idiom.rs                                 330
    addr_taken.rs                                125
    const_fold.rs                                564
    container_acquire.rs                         278
    dce.rs                                       278
    materialize_temps.rs                         465
    mod.rs                                       143
    param_rc_convention.rs                       461
    peephole.rs                                 1043
    pipeline.rs                                  406
    prim_bound_dispatch.rs                       168
    refcount_balance.rs                          855
    return_widening.rs                           203
    safe_field_narrow.rs                         198
    strength_reduce.rs                           776
    transform.rs                                  89
    transforms_schedule/                       596  (3 fichiers)
      mod.rs                                     345
      post_check.rs                              160
      pre_check.rs                                91
    alias/                                     205  (1 fichiers)
      mod.rs                                     205
    array_idioms/                             2988  (7 fichiers)
      alias.rs                                   294
      array_move.rs                              427
      calloc_elision.rs                          194
      fission.rs                                 480
      for_loop.rs                                495
      mod.rs                                     727
      recognise.rs                               371
    async_lowering/                           3221  (6 fichiers)
      extract.rs                                 219
      frame.rs                                   271
      mod.rs                                    1084
      normalize.rs                               356
      rewrite.rs                                 477
      segments.rs                                814
    auto_vectorize/                           2816  (5 fichiers)
      emit.rs                                   1060
      legality.rs                                447
      mod.rs                                     478
      node.rs                                    103
      reduce.rs                                  728
    cse/                                      1364  (3 fichiers)
      key.rs                                     258
      mod.rs                                     942
      writes.rs                                  164
    ctor_inline/                               798  (2 fichiers)
      mod.rs                                     710
      substitute.rs                               88
    drop_insertion/                           6339  (11 fichiers)
      collectors.rs                              584
      emit_dec.rs                                471
      handle_decl.rs                             396
      handle_stmt.rs                             561
      local_cfg.rs                               399
      local_flow.rs                              353
      local_reclaim.rs                           587
      mod.rs                                    1942
      returns_fresh.rs                           281
      terminates.rs                               80
      walker_ops.rs                              685
    escape/                                   4669  (14 fichiers)
      mod.rs                                     150
      origin.rs                                  179
      owned_stack.rs                             454
      owned_util.rs                               46
      positions.rs                               202
      promoter.rs                                140
      seal.rs                                    305
      tests.rs                                  1179  [test]
      arena/                                  1463  (4 fichiers)
        escape.rs                                610
        frame_util.rs                             25
        mod.rs                                   749
        promote.rs                                79
      collector/                               551  (2 fichiers)
        mod.rs                                   216
        walk.rs                                  335
    field_reclaim/                             912  (3 fichiers)
      eligibility.rs                             623
      emit.rs                                    242
      mod.rs                                      47
    inline_trivial/                            809  (2 fichiers)
      mod.rs                                     673
      substitute.rs                              136
    licm/                                     1979  (3 fichiers)
      invariance.rs                              709
      load_hoist.rs                               48
      mod.rs                                    1222
    monotonic_break/                          1015  (3 fichiers)
      mod.rs                                     716
      pattern.rs                                 235
      rewrite.rs                                  64
    peephole/                                 1043  (4 fichiers)
      bool_literal.rs                             88
      narrow.rs                                  657
      three_way.rs                               123
      vector.rs                                  175
    realloc_idiom/                            1510  (4 fichiers)
      mod.rs                                     252
      places.rs                                  237
      recognise.rs                               225
      tests.rs                                   796  [test]
    self_tail_call/                           1042  (2 fichiers)
      mod.rs                                     738
      rewrite.rs                                 304
    slot_class/                                412  (2 fichiers)
      mod.rs                                     325
      mutation_visitor.rs                         87
    uninit_alloc/                             1054  (3 fichiers)
      detect.rs                                  197
      local_uses.rs                              198
      mod.rs                                     659
    upsert_idiom/                             1166  (5 fichiers)
      inert.rs                                   122
      mod.rs                                     332
      recognise.rs                               224
      roles.rs                                    62
      tests.rs                                   426  [test]
  hir_shared/                                 2098  (10 fichiers)
    int_transfers.rs                             104
    local_writes.rs                              235
    mod.rs                                        48
    ownership_facts.rs                           197
    param_capture.rs                             492
    rc_coownership.rs                            250
    reclaim_facts.rs                             338
    schedule_report.rs                            40
    string_facts.rs                              173
    unwind_sites.rs                              221
  pretty/                                     2117  (7 fichiers)
    mod.rs                                       286
    hir_dump/                                 1831  (6 fichiers)
      decisions.rs                               136
      expr.rs                                    611
      loops.rs                                   155
      mod.rs                                     402
      ops.rs                                      84
      stmt.rs                                    443
  tests/                                      5776  (24 fichiers)
    enumerated_calls.rs                          102  [test]
    error_cases.rs                               380  [test]
    field_inline.rs                              349  [test]
    invariants.rs                                682  [test]
    mod.rs                                        74  [test]
    native_layout.rs                             139  [test]
    pipeline_gating.rs                            64  [test]
    relational_class_invariant_stamp.rs          312  [test]
    relational_consume.rs                        207  [test]
    relational_interproc.rs                      153  [test]
    relational_invariant.rs                      568  [test]
    relational_whole_program.rs                  228  [test]
    relational_write_shape.rs                    301  [test]
    strict_errors.rs                              89  [test]
    workspace.rs                                 183  [test]
    core/                                     1945  (9 fichiers)
      control_flow.rs                            210  [test]
      declarations.rs                            265  [test]
      error_cases.rs                             286  [test]
      imports.rs                                 229  [test]
      mod.rs                                      25  [test]
      operators.rs                               155  [test]
      scope.rs                                   124  [test]
      simd.rs                                    517  [test]
      types.rs                                   134  [test]
tests/
  generics.rs                                    146  [test]
  invariants.rs                                  846  [test]
  node_id_uniqueness.rs                          158  [test]
  samples.rs                                     400  [test]
```
