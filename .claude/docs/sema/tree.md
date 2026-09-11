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
  (`buf_count`) to 12 972 lines and 53 files (`relational`), and a row's
  internal order is described by no table.

## What this crate does not hold

The foundation the pass families stand on is a **separate crate**,
[`axle_hir_facts`](../../../crates/2-sema/axle_hir_facts/README.md): what
several families read and no family owns — the call graph, the HIR→CFG descent,
the place classifiers, the ownership tables, the integer transfers. The boundary
is a crate rather than a module because Rust enforces no order between modules
of one crate, so "nothing in the foundation reaches back up into a consumer" is
a claim only a crate boundary can hold. Its membership rule is on its README,
and that rule is what keeps it from becoming a junk drawer.

`pass/` holds the schedule's own vocabulary rather than any fact about a
program, and `slot_preserving` sits under `hir_passes/upsert_idiom/`, its one
reader.

## Volumetrics

`axle_sema` alone; the shared fact layer is counted separately below. Measured
with the watchdogs' own `test_region_lines`, so the reading matches what
`check_file_lengths.sh` counts as production.

| Directory | Lines | Files | Role |
|---|---:|---:|---|
| `hir_analyses/` | 48 473 | 158 | Derive-and-stamp passes. Supplies the 53-row analyses table. |
| `hir_passes/` | 48 048 | 111 | HIR-rewriting passes. Supplies the two transform tables, five rows of the check table, one row of the analyses table, and four hand-placed steps. |
| `hir_builder/` | 47 677 | 187 | AST → HIR lowering, id tables, stdlib synthesis, generic instantiation, **and** the pipeline orchestrator. |
| `hir_checks/` | 11 809 | 45 | Diagnostic-only walkers. Supplies 14 rows of the check table and 2 post-analyses steps. |
| `tests/` (in `src/`) | 6 417 | 27 | Crate-internal integration tests, incl. `invariants.rs`. |
| `error/` | 3 352 | 24 | `SemanticError`, `ErrorCode`, the `msg::*` factories (CONV-008). |
| `pretty/` | 2 137 | 7 | `pretty_type` (CONV-009) + the HIR dump. |
| `assignability/` | 1 033 | 2 | The assignability relation, shared by lowering and the checks. |
| `pass/` | 601 | 4 | The Axle half of the kernel's pass driver: the invalidation domain (`facts`), the schedule's diagnostic sink (`report`), the ran/changed observer (`watch`). Read by all three schedule tables, owned by none. |
| `tests/` (crate root) | 1 935 | 6 | `invariants.rs`, `samples.rs`, `generics.rs`, `node_id_uniqueness.rs`, `transform_independence.rs`, `support/`. |

The ten largest single files (production + inline tests):

| Lines | File |
|---:|---|
| 1 997 | `hir_passes/drop_insertion/mod.rs` |
| 1 222 | `hir_passes/licm/mod.rs` |
| 1 192 | `hir_passes/escape/tests.rs` |
| 1 133 | `hir_analyses/loop_arena_scope/mod.rs` |
| 1 121 | `hir_analyses/ffi_string_ownership/mod.rs` |
| 1 099 | `hir_passes/upsert_idiom/slot_preserving.rs` |
| 1 084 | `hir_passes/async_lowering/mod.rs` |
| 1 060 | `hir_passes/auto_vectorize/emit.rs` |
| 1 044 | `hir_passes/peephole.rs` |
| 1 013 | `hir_passes/upsert_idiom/tests.rs` |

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
field_len · index_signedness · scalar_signedness · div_guard · range · bounds_dom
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
(`SemanticError::pass_schedule_invalid`, via `axle_sema::pass::report`)
rather than run out of order — per table at construction, and once per process
across all four (`hir_builder::pipeline::whole_order`).

## Kernel mechanism

`axle_sema_kernel::pass` offers one driver, `pass::Pipeline`, and all four tables
ride it: declared order, `requires` / `provides` / `forbids` validation, the two
`PassTier` rules, gating on the context *and the sink so far*, per-row timing,
`on_ran`, a `PassObserver`, driver-applied invalidation, and `run_to_fixpoint`.

**Invalidation** is live, over one fact. `Inv` is
`axle_sema::pass::facts::FactSet`, and `SemaFact::DropPlan` carries what has actually
gone stale: the scope-exit cleanups match the allocations they were chosen for.
`drop_insertion` publishes it through its row's `on_ran`; the three rows that
move where a binding's storage lives (`escape_promote`, `ctor_inline`,
`array_idioms`) declare it destroyed; the driver applies. Run one of them after
the producer and `assert_analyses_ran` names the fact instead of the program
freeing a frame address (ledger §0.0.3).

The domain grows one incident at a time, which is deliberate — the direction of
conservativity inverts here. Applying an invalidation *clears*, it does not
recompute, so over-declaring is not a wasted recomputation as it is in the
kernel: it is a false report on a correct pipeline. `axle_sema/src/pass/facts.rs` states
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
- **`pass::watch::observer`** — a decision-field fingerprint before and after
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

The second is what found the escape-fact defect on its first run: thirteen samples
behaved differently, and eleven of them because an owned class local left on the
heap got no destructor. The repair was to stop reading the *rewrite* as the fact
— `escape_analyse` stamps `AllocEscape` on every allocation, and `drop_insertion`
reads that instead of the surviving shape.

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

> **The counts and the membership are hand-maintained, and they drift.** No tool
> produces this block, so a file added or a body grown updates it only if its
> author remembers. Read the taxonomy — which directory holds what, and which
> pass family a module belongs to — as authoritative, and the numbers as an
> order of magnitude. Ledger §59 carries the fix.

```
src/
  lib.rs                                      78
  assignability/                            1033  (2 fichiers)
    mod.rs                                   721
    rules.rs                                 312
  error/                                    3352  (24 fichiers)
    code.rs                                  589
    diag.rs                                  219
    mod.rs                                    22
    msg/                                    2522  (21 fichiers)
      access.rs                              197
      arith.rs                               106
      async_rules.rs                          49
      bounds.rs                               25
      concurrency.rs                          99
      exception.rs                            97
      flow.rs                                336
      globals.rs                              19
      internal.rs                            159
      layout.rs                              106
      memory.rs                               27
      mod.rs                                  26
      name.rs                                223
      oop.rs                                 235
      ownership.rs                            82
      pattern.rs                              69
      simd.rs                                122
      target.rs                               67
      tuple.rs                                46
      types.rs                               288
      unsupported.rs                         144
  hir_analyses/                            48473  (158 fichiers)
    address_taken.rs                         342
    arena_usage.rs                           109
    bounds_dom.rs                            877
    buf_count.rs                              60
    call_effects.rs                          251
    call_graph.rs                            140
    cold_fn.rs                               532
    ctor_init.rs                             982
    div_facts.rs                             218
    div_guard.rs                             565
    enumerated_calls.rs                      261
    hash_key_usage.rs                        170
    inline_decision.rs                       398
    inline_expansion.rs                       96
    intrinsic_lowering.rs                    106
    len_source.rs                            205
    length_narrowing.rs                       96
    load_abi_attrs.rs                        344
    loop_invariant_divisor.rs                406
    loop_shape.rs                            206
    main_signature.rs                         65
    malloc_check_downgrade.rs                 88
    may_throw.rs                             562
    mod.rs                                   120
    mul_induction.rs                         485
    nofree.rs                                474
    nonneg_facts.rs                          383
    nonneg_params.rs                         645
    param_abi_attrs.rs                       825
    param_ref_attrs.rs                      1008
    positive_range.rs                        306
    purity.rs                                475
    return_summary.rs                        254
    returns_owned_string.rs                  298
    rtti_layout.rs                           344
    scalar_signedness.rs                     246
    schedule.rs                              716
    shared_weak_usage.rs                     177
    subclass_closure.rs                      112
    tail_call.rs                             214
    tail_expr.rs                              78
    template_body.rs                         165
    trait_box_synth.rs                        61
    trait_dispatch_rows.rs                   242
    trait_impl_closure.rs                     99
    trip_count.rs                            295
    zero_init.rs                             217
    alloc_routing/                          1132  (3 fichiers)
      mod.rs                                 226
      strategy.rs                            532
      tests.rs                               374  [test]
    assume_utility/                          900  (4 fichiers)
      inert.rs                                60
      mod.rs                                 447
      narrow.rs                               58
      tested.rs                              335
    bounds_dom/                              436  (1 fichiers)
      sig.rs                                 436
    bounds_redundancy/                      1144  (5 fichiers)
      access.rs                              175
      mod.rs                                 307
      scan.rs                                363
      spine.rs                               129
      scan/                                  170  (1 fichiers)
        tests.rs                             170  [test]
    buf_count/                               170  (1 fichiers)
      tests.rs                               170  [test]
    ffi_string_ownership/                   2274  (5 fichiers)
      disqualify.rs                          289
      facts.rs                               256
      mod.rs                                1121
      array_elems/                           608  (2 fichiers)
        disqualify.rs                        352
        mod.rs                               256
    field_inline/                            752  (3 fichiers)
      gate.rs                                262
      mod.rs                                 159
      scan.rs                                331
    field_layout/                            694  (2 fichiers)
      mod.rs                                 441
      rank.rs                                253
    index_signedness/                        703  (3 fichiers)
      mod.rs                                  68
      nonneg.rs                              461
      stamp.rs                               174
    len_source/                              175  (1 fichiers)
      tests.rs                               175  [test]
    loop_arena_scope/                       1386  (2 fichiers)
      checker.rs                             253
      mod.rs                                1133
    loop_bounds_hoist/                      2296  (8 fichiers)
      bound_invariance.rs                    257
      every_iteration.rs                     499
      forof.rs                               165
      keys.rs                                173
      mod.rs                                 127
      scan.rs                                594
      verdict.rs                             127
      whileloop.rs                           354
    loop_unroll/                            1648  (6 fichiers)
      mod.rs                                 383
      nested.rs                              156
      random_access.rs                       614
      small_unroll.rs                         89
      strided.rs                             231
      vector_main.rs                         175
    range/                                  3350  (7 fichiers)
      carry.rs                               230
      env.rs                                 541
      eval.rs                                660
      eval_pure.rs                           342
      interp.rs                              549
      mod.rs                                 926
      place.rs                               102
    relational/                            13004  (53 fichiers)
      accessor_stamp.rs                       86
      cfg.rs                                 391
      cfg_types.rs                           176
      class_invariant.rs                      74
      consume.rs                             149
      decompose.rs                           569
      external_write.rs                       89
      extract.rs                             560
      fault_stamp.rs                         176
      fault_summary.rs                       105
      field_mutation.rs                      126
      flow.rs                                395
      grow.rs                                346
      grow_precondition.rs                   369
      interface.rs                           285
      invariant.rs                           482
      invariant_solve.rs                     160
      mod.rs                                 422
      nonneg.rs                              637
      place_inv.rs                            28
      positivity.rs                          274
      positivity_discharge.rs                329
      positivity_local.rs                    320
      read_solved.rs                         197
      record.rs                              117
      seed.rs                                106
      size_ctx.rs                            395
      terms.rs                               299
      trace.rs                               296
      ty_facts.rs                            123
      units.rs                               203
      whole_program.rs                       420
      width_stamp.rs                         239
      cfg/                                   840  (6 fichiers)
        expr.rs                              179
        queries.rs                           136
        shape.rs                             101
        stmt.rs                              156
        tests.rs                             152  [test]
        wire.rs                              116
      fault_lower/                          1567  (7 fichiers)
        guard.rs                             174
        kill.rs                              123
        mod.rs                               308
        recognise.rs                         344
        route.rs                             168
        splice.rs                             78
        write.rs                             372
      interproc_fault/                       470  (2 fichiers)
        call_site.rs                         171
        mod.rs                               299
      size_effect/                           680  (2 fichiers)
        derive.rs                            381
        mod.rs                               299
      whole_program/                         504  (3 fichiers)
        keys.rs                              129
        propose.rs                           259
        sites.rs                             116
    termination/                            1333  (5 fichiers)
      call_edges.rs                           61
      counted_for.rs                         244
      loop_class.rs                           80
      mod.rs                                 436
      tests.rs                               512  [test]
    thread_locality/                        1845  (3 fichiers)
      mod.rs                                 755
      seed.rs                                372
      stamp.rs                               718
  hir_builder/                             47677  (187 fichiers)
    declaration_visitor.rs                    98
    exports.rs                                92
    mod.rs                                   432
    module_key.rs                             91
    null_propagate.rs                        291
    null_scope.rs                            170
    scope.rs                                 325
    synthesis.rs                             545
    type_propagate.rs                        193
    type_scope.rs                            162
    bounds/                                 1749  (4 fichiers)
      infer.rs                               461
      mod.rs                                 530
      propagate.rs                           392
      scope.rs                               366
    ctx/                                    1295  (5 fichiers)
      callable.rs                            117
      function_ctx.rs                        145
      lower_ctx.rs                           841
      mod.rs                                  29
      snapshot.rs                            163
    expr/                                  19622  (81 fichiers)
      layout_query.rs                        153
      mod.rs                                 420
      tests.rs                               317  [test]
      thin_fn.rs                             161
      access_grp/                           1436  (5 fichiers)
        access.rs                            550
        builtin_property_lowering.rs          85
        lvalue.rs                            541
        mod.rs                                13
        pointer_ops.rs                       247
      assignment/                           1243  (4 fichiers)
        classify.rs                           47
        mod.rs                               706
        narrowing.rs                          85
        rmw.rs                               405
      binary/                               1237  (6 fichiers)
        arith.rs                             408
        bit.rs                               220
        cmp.rs                               246
        logic.rs                             101
        mod.rs                                66
        range.rs                             196
      coerce/                               1869  (7 fichiers)
        cast_classify.rs                     194
        fn_ptr_cast.rs                        64
        into_slot.rs                         166
        mod.rs                                11
        string_concat.rs                     359
        type_ops.rs                          749
        unary.rs                             326
      ctrl/                                 2957  (8 fichiers)
        catch_expr.rs                        313
        lambda.rs                            528
        lambda_capture.rs                    185
        match_type.rs                        213
        mod.rs                               213
        match_expr/                         1829  (4 fichiers)
          exhaustive.rs                      272
          mod.rs                             839
          pattern_lower.rs                   561
          pattern_variant.rs                 157
      dispatch/                             6673  (36 fichiers)
        calls_tests.rs                       619  [test]
        concurrency.rs                       263
        mod.rs                                10
        calls/                              5994  (34 fichiers)
          async_call.rs                      111
          checked_narrow.rs                  203
          enum_ctor.rs                       132
          free_function.rs                   484
          lambda_args.rs                     232
          method.rs                          344
          mod.rs                              51
          named_args.rs                      145
          primitives.rs                      130
          resolution.rs                      175
          return_ty.rs                       127
          safe_method.rs                      49
          safe_nav.rs                        148
          scoped_call.rs                     193
          shared_call.rs                      91
          signature.rs                       349
          static_call.rs                     218
          struct_receiver.rs                  34
          task_methods.rs                     94
          trait_dispatch.rs                  288
          trait_fallback.rs                  126
          unchecked_index.rs                 377
          weak_call.rs                        39
          method/                            158  (1 fichiers)
            finish.rs                        158
          trait_box/                         557  (2 fichiers)
            mod.rs                           236
            synth.rs                         321
          vector_builtins/                  1139  (8 fichiers)
            blend.rs                          68
            helpers.rs                       110
            lane.rs                          118
            mask.rs                           99
            memory.rs                         40
            mod.rs                           420
            shape.rs                         198
            splat.rs                          86
      leaves/                               1250  (5 fichiers)
        identifier.rs                        300
        literals.rs                          308
        mod.rs                                 8
        scoped_path.rs                       533
        self_expr.rs                         101
      mem/                                  2430  (8 fichiers)
        allocation.rs                        306
        allocation_tests.rs                  112  [test]
        array_concat.rs                      344
        collections.rs                       758
        ctor_check.rs                        176
        mod.rs                                15
        owning_array.rs                      173
        struct_literal.rs                    546
    function/                               1528  (8 fichiers)
      builder.rs                             449
      declared.rs                             41
      fp_mode.rs                              41
      lower_param.rs                          60
      mod.rs                                 726
      throws.rs                               19
      trait_methods.rs                       138
      upsert_role.rs                          54
    int_eval/                                456  (2 fichiers)
      limits.rs                               92
      mod.rs                                 364
    passes/                                 3484  (10 fichiers)
      field_layouts.rs                       246
      global_const_eval.rs                   537
      inheritance_check.rs                   316
      lower_decls.rs                         582
      mod.rs                                 212
      preregister_ids.rs                     424
      preregister_signatures.rs              302
      target_filter.rs                       537
      use_tree.rs                            266
      xcrate.rs                               62
    pipeline/                               1177  (6 fichiers)
      checks_schedule.rs                     306
      front.rs                               208
      mod.rs                                  14
      orchestrate.rs                         443
      support.rs                              41
      whole_order.rs                         165
    stdlib_class/                           7958  (32 fichiers)
      body_remap.rs                          256
      ctor_shape.rs                          117
      definition.rs                          102
      free_function.rs                       211
      generic_template.rs                    303
      handle_verdict.rs                       69
      mod.rs                                 197
      native_fn.rs                           212
      register.rs                            472
      register_methods.rs                    112
      synthesize.rs                          898
      synthesize_const.rs                     71
      synthesize_struct.rs                   147
      synthesize_trait.rs                    221
      type_ref.rs                            501
      instantiate/                          4171  (18 fichiers)
        args.rs                              126
        body_subst.rs                         90
        bounds.rs                            297
        element_ownership.rs                 263
        element_reclaim.rs                   437
        free_fn.rs                           175
        match_type_fold.rs                   135
        method_clone.rs                      320
        mint.rs                               96
        mod.rs                               567
        queries.rs                            73
        respecialise.rs                       64
        subst.rs                             438
        table_rebuild.rs                      79
        when_materialise.rs                  116
        fuse_entries/                        895  (3 fichiers)
          mod.rs                             334
          rewrite.rs                         386
          verify.rs                          175
    stmt/                                   2824  (11 fichiers)
      block.rs                               205
      destructure.rs                         181
      exceptions.rs                          386
      if_stmt.rs                             117
      loops.rs                               434
      misc.rs                                261
      mod.rs                                 290
      release_slot.rs                        133
      return_stmt.rs                         122
      var_decl.rs                            473
      loops/                                 222  (1 fichiers)
        for_of_array.rs                      222
    synth_dtor/                             1284  (3 fichiers)
      field_cleanup.rs                       190
      mod.rs                                 938
      stamp.rs                               156
    tables/                                  612  (2 fichiers)
      mod.rs                                 454
      signatures.rs                          158
    type_def/                               3018  (13 fichiers)
      alias.rs                                19
      class.rs                               331
      class_inherit.rs                       168
      enum_.rs                               430
      layout.rs                               72
      layout_decl.rs                          53
      mod.rs                                 326
      struct_.rs                             122
      supertypes.rs                           87
      trait_def.rs                           289
      trait_default.rs                       727
      trait_default_value.rs                 237
      when_methods.rs                        157
    types/                                  1144  (5 fichiers)
      mod.rs                                 277
      named_refs.rs                          125
      names.rs                               178
      resolve_ctx.rs                         288
      tests.rs                               276  [test]
    util/                                      3  (1 fichiers)
      mod.rs                                   3
  hir_checks/                              11809  (45 fichiers)
    aggregate_equality.rs                    161
    async_check.rs                           734
    closeable_check.rs                       595
    closure_capture.rs                       176
    double_await.rs                          784
    enum_payload.rs                           43
    exception_check.rs                       407
    exception_taxonomy.rs                     99
    extern_layout.rs                         223
    harness.rs                                27
    main_present.rs                          123
    mod.rs                                    76
    nullable_repr.rs                         134
    range_check.rs                           230
    return_type.rs                           294
    trait_conformance.rs                     745
    trait_field_gate.rs                       94
    trait_handle_dispatch.rs                 241
    type_circuit.rs                          176
    unsupported_features.rs                  317
    value_trait_use.rs                       112
    zero_init_owner.rs                       151
    ctor_field_init/                         556  (4 fichiers)
      fields.rs                               63
      mod.rs                                  89
      no_constructor.rs                       53
      walk.rs                                351
    flow/                                   2369  (8 fichiers)
      bare_return.rs                          89
      bool_condition.rs                      216
      break_continue.rs                      353
      mod.rs                                 120
      reachable_return.rs                    394
      definite_assignment/                  1197  (3 fichiers)
        assign_target.rs                      37
        collect.rs                           294
        mod.rs                               866
    ownership/                              3103  (12 fichiers)
      borrow_escape.rs                       573
      mod.rs                                 108
      mutate.rs                              160
      receiver_mut.rs                        149
      flow/                                 2113  (8 fichiers)
        diagnostics.rs                       172
        mod.rs                               508
        state.rs                             475
        tracker.rs                            83
        walk/                                875  (4 fichiers)
          branches.rs                        137
          expr.rs                            421
          mod.rs                              94
          stmt.rs                            223
  hir_passes/                              48290  (112 fichiers)
    abs_idiom.rs                             330
    addr_taken.rs                            125
    const_fold.rs                            755
    container_acquire.rs                     278
    dce.rs                                   278
    materialize_temps.rs                     469
    mod.rs                                   144
    param_rc_convention.rs                   462
    own_arg_temps.rs                         242
    peephole.rs                             1044
    pipeline.rs                              602
    prim_bound_dispatch.rs                   168
    refcount_balance.rs                      861
    return_widening.rs                       203
    safe_field_narrow.rs                     198
    strength_reduce.rs                       787
    transform.rs                             208
    array_idioms/                           3003  (7 fichiers)
      alias.rs                               294
      array_move.rs                          442
      calloc_elision.rs                      194
      fission.rs                             480
      for_loop.rs                            495
      mod.rs                                 727
      recognise.rs                           371
    async_lowering/                         3294  (6 fichiers)
      extract.rs                             219
      frame.rs                               280
      mod.rs                                1137
      normalize.rs                           359
      rewrite.rs                             485
      segments.rs                            814
    auto_vectorize/                         2821  (5 fichiers)
      emit.rs                               1060
      legality.rs                            452
      mod.rs                                 478
      node.rs                                103
      reduce.rs                              728
    cse/                                    1381  (3 fichiers)
      key.rs                                 275
      mod.rs                                 942
      writes.rs                              164
    ctor_inline/                             788  (2 fichiers)
      mod.rs                                 712
      substitute.rs                           76
    drop_insertion/                         8116  (17 fichiers)
      block_tail.rs                          193
      classify.rs                             68
      collectors.rs                         1002
      emit_dec.rs                            464
      explicit_free.rs                       152
      handle_decl.rs                         270
      handle_return.rs                       113
      handle_stmt.rs                         510
      local_cfg.rs                           348
      local_flow.rs                          431
      local_reclaim.rs                       589
      mod.rs                                2090
      own_params.rs                          164
      release.rs                             343
      returns_fresh.rs                       710
      terminates.rs                           80
      walker_ops.rs                          589
    escape/                                 4719  (14 fichiers)
      mod.rs                                 172
      origin.rs                              179
      owned_stack.rs                         455
      owned_util.rs                          108
      promoter.rs                            137
      seal.rs                                306
      stamp.rs                                62
      tests.rs                              1192  [test]
      arena/                                1552  (4 fichiers)
        escape.rs                            615
        frame_util.rs                         25
        mod.rs                               795
        promote.rs                           117
      collector/                             556  (2 fichiers)
        mod.rs                               216
        walk.rs                              340
    factory_inline/                          288  (1 fichiers)
      mod.rs                                 288
    field_reclaim/                           914  (3 fichiers)
      eligibility.rs                         625
      emit.rs                                242
      mod.rs                                  47
    gather_prefetch/                        1783  (4 fichiers)
      declared.rs                             66
      mod.rs                                 370
      recognise.rs                           332
      tests.rs                              1015  [test]
    inline_trivial/                          758  (2 fichiers)
      mod.rs                                 673
      substitute.rs                           85
    licm/                                   1979  (3 fichiers)
      invariance.rs                          709
      load_hoist.rs                           48
      mod.rs                                1222
    monotonic_break/                        1016  (3 fichiers)
      mod.rs                                 717
      pattern.rs                             235
      rewrite.rs                              64
    peephole/                               1048  (4 fichiers)
      bool_literal.rs                         88
      narrow.rs                              662
      three_way.rs                           123
      vector.rs                              175
    realloc_idiom/                          1510  (4 fichiers)
      mod.rs                                 252
      places.rs                              237
      recognise.rs                           225
      tests.rs                               796  [test]
    self_tail_call/                         1253  (2 fichiers)
      mod.rs                                 949
      rewrite.rs                             304
    slot_class/                              412  (2 fichiers)
      mod.rs                                 325
      mutation_visitor.rs                     87
    transforms_schedule/                     658  (3 fichiers)
      mod.rs                                 348
      post_check.rs                          184
      pre_check.rs                           126
    uninit_alloc/                           1054  (3 fichiers)
      detect.rs                              197
      local_uses.rs                          198
      mod.rs                                 659
    upsert_idiom/                           4341  (7 fichiers)
      inert.rs                               441
      mod.rs                                 347
      recognise.rs                           214
      roles.rs                               674
      shape.rs                               552
      slot_preserving.rs                    1100
      tests.rs                              1013  [test]
  pass/                                      601  (4 fichiers)
    facts.rs                                 195
    mod.rs                                    40
    report.rs                                 66
    watch.rs                                 300
  pretty/                                   2137  (7 fichiers)
    mod.rs                                   288
    hir_dump/                               1849  (6 fichiers)
      decisions.rs                           136
      expr.rs                                629
      loops.rs                               155
      mod.rs                                 402
      ops.rs                                  84
      stmt.rs                                443
  tests/                                    6417  (27 fichiers)
    enumerated_calls.rs                      102  [test]
    error_cases.rs                           386  [test]
    escape_stamp.rs                           93  [test]
    extern_layout.rs                         159  [test]
    field_inline.rs                          349  [test]
    invariants.rs                            682  [test]
    mod.rs                                    77  [test]
    param_alias_release.rs                   303  [test]
    pipeline_gating.rs                        64  [test]
    relational_class_invariant_stamp.rs      312  [test]
    relational_consume.rs                    207  [test]
    relational_interproc.rs                  153  [test]
    relational_invariant.rs                  568  [test]
    relational_whole_program.rs              228  [test]
    relational_write_shape.rs                301  [test]
    strict_errors.rs                         167  [test]
    super_call_self_attrs.rs                  86  [test]
    workspace.rs                             200  [test]
    core/                                   1980  (9 fichiers)
      control_flow.rs                        225  [test]
      declarations.rs                        265  [test]
      error_cases.rs                         286  [test]
      imports.rs                             249  [test]
      mod.rs                                  25  [test]
      operators.rs                           155  [test]
      scope.rs                               124  [test]
      simd.rs                                517  [test]
      types.rs                               134  [test]
```

### `axle_hir_facts` — the shared fact layer

The derivations several pass families read. Its membership rule is on its
[README](../../../crates/2-sema/axle_hir_facts/README.md).

```
src/
  lib.rs                                      64
  test_support.rs                             38
  call/                                      862  (5 fichiers)
    edge.rs                                   77
    from_hir.rs                              372
    mod.rs                                    19
    param_index.rs                           249
    resolve.rs                               145
  cfg/                                       887  (3 fichiers)
    descent.rs                               649
    mod.rs                                    15
    unwind.rs                                223
  int/                                       488  (3 fichiers)
    mod.rs                                    24
    transfers.rs                             167
    ty_range.rs                              297
  ownership/                                2903  (10 fichiers)
    escape.rs                                202
    mod.rs                                    42
    rc.rs                                    247
    reclaim.rs                               338
    retention.rs                             321
    strings.rs                               169
    param/                                  1584  (4 fichiers)
      mod.rs                                  19
      store_away.rs                          789
      capture/                               776  (2 fichiers)
        mod.rs                               500
        walk.rs                              276
  place/                                     945  (5 fichiers)
    alias.rs                                 210
    index.rs                                 266
    mod.rs                                    33
    root.rs                                  200
    writes.rs                                236
```
