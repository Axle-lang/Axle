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

`axle_sema` alone; the shared fact layer is counted separately below. Every
number on this page is **production lines** — total minus every `#[cfg(test)]`
region, read through the watchdogs' own `test_region_lines`, so a row here and
`axle_internal_lint`'s `file-too-long` cap answer about one thing. The rows
below are read off the [full tree](#full-tree), which is generated and gated by
[`check_sema_tree_is_current.sh`](../../../tools/watchdogs/check_sema_tree_is_current.sh);
they are a summary of it and are still written by hand.

| Directory | Lines | Files | Role |
|---|---:|---:|---|
| `hir_analyses/` | 31 202 | 167 | Derive-and-stamp passes. Supplies the 54-row analyses table. |
| `hir_passes/` | 27 961 | 128 | HIR-rewriting passes. Supplies the two transform tables, five rows of the check table, one row of the analyses table, and four hand-placed steps. |
| `hir_builder/` | 39 580 | 222 | AST → HIR lowering, id tables, stdlib synthesis, generic instantiation, **and** the pipeline orchestrator. |
| `hir_checks/` | 7 048 | 46 | Diagnostic-only walkers. Supplies 19 rows of the check table and 2 post-analyses steps. |
| `tests/` (in `src/`) | 7 141 | 31 | Crate-internal integration tests, incl. `invariants.rs`. |
| `error/` | 3 561 | 24 | `SemanticError`, `ErrorCode`, the `msg::*` factories (CONV-008). |
| `pretty/` | 1 651 | 7 | `pretty_type` (CONV-009) + the HIR dump. |
| `assignability/` | 611 | 2 | The assignability relation, shared by lowering and the checks. |
| `pass/` | 339 | 4 | The Axle half of the kernel's pass driver: the invalidation domain (`facts`), the schedule's diagnostic sink (`report`), the ran/changed observer (`watch`). Read by all three schedule tables, owned by none. |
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
| 5 | pre-check transforms | 8 | `Pipeline` (`pre_check::pre_check_schedule`) | ✅ per row |
| 6 | `returns_owned_string::compute` | 1 | hand | ✅ |
| 7 | `upsert_idiom::run` | 1 | hand | ✅ |
| 8 | `container_acquire::run` | 1 | hand | ✅ |
| 9 | `materialize_temps::run` | 1 | hand | ✅ |
| 10 | blocking checks + interleaved transforms | 26 | `Pipeline` (`checks_schedule`) | ✅ per row |
| 11 | `ffi_string_ownership::compute` | 1 | hand | ❌ |
| 12 | `ffi_string_ownership::compute_array_elems` | 1 | hand | ❌ |
| 13 | `async_lowering::run` | 1 | hand | ❌ |
| 14 | post-check transforms | 14 | `Pipeline` (`post_check::post_check_schedule`) | ✅ per row |
| 15 | analyses | 54 | `Pipeline` (`hir_analyses::schedule`) | ✅ per row |
| 16 | `assert_invariants` (debug) then `value_trait_use` + `trait_field_gate` | 3 | hand | ❌ |

Stages 11–13 and 16 do not appear in `axle build --verbose`; they are the four
steps of the pipeline with no timing row.

### Stage 10 — blocking checks (26 rows)

20 diagnostic-only checks and 6 HIR-rewriting transforms, interleaved:

```
ownership · ⟂own_arg_temps · ⟂param_rc_convention · ⟂local_nullability
⟂refcount_balance · ⟂drop_insertion · exception_check · flow · ctor_field_init · return_type
⟂return_widening · range_check · double_await · async_check · closeable_check
closure_capture · trait_conformance · type_circuit · enum_payload · nullable_repr
extern_layout · catalogued_import · unsupported_features · aggregate_equality
allocation_count
main_present(gated)
```

`⟂` marks a rewriting transform. `drop_insertion` both rewrites and pushes
errors. `main_present` is the one gated row (`require_main && !is_stdlib_module`).

### Stage 15 — analyses (54 rows)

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
`FactSet::NONE`, each for a reason written at its row. The other fifty-one are a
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
2. **The blocking-check table** — the 20 `hir_checks` rows.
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

The tier is claimed only by the nineteen transforms (`Transform::tier`), where two
differential guards hold it to its word. The 54 analyses rows are all `Lower`,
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
| `-O1` *(default)* | all nineteen | none |
| `-O2` / `-O3` | all nineteen | `-O2` / `-O3` |

`OptLevel::enables_hir_transforms()` is the floor switch, threaded through
`AnalyzeOptions::run_optional_passes` → `LowerCtx` → `PipelineConfig`. Before
it existed the level reached codegen only, so no configuration ran fewer HIR
rewrites and "is an optimisation responsible for this" had no way to be asked.

`AnalyzeOptions::disabled_transforms` remains, for attribution rather than for a
level: it names *individual* passes to drop. Its callers are the `axle_mcp`
`axle_matrix` tool and the diagnostics differential.

The analyses honour the floor too: 18 of the 54 rows carry `optional(…)` and are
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

Generated, and gated: `check_sema_tree_is_current.sh` regenerates this block
from the tree and fails when the page and the tree disagree, so a file added or
a body grown cannot leave it behind. Regenerate with `--write`.

A number is the file's production lines. `[test]` marks a file its parent
declares under `#[cfg(test)] mod …` — whole-cloth test code that the boundary
scanner cannot see from inside, listed with its raw lines so its size is
visible without being counted as production. Files come first in name order,
then subdirectories.

```
src/
  lib.rs                                      79
  assignability/                             632  (2 fichiers)
    mod.rs                                   293
    rules.rs                                 339
  error/                                    3968  (25 fichiers)
    code.rs                                  624
    diag.rs                                  162
    mod.rs                                    22
    msg/                                    3160  (22 fichiers)
      access.rs                              245
      annotation.rs                          229
      arith.rs                               123
      async_rules.rs                          49
      bounds.rs                               50
      concurrency.rs                          99
      exception.rs                            97
      flow.rs                                337
      globals.rs                              19
      internal.rs                            187
      layout.rs                              138
      memory.rs                               76
      mod.rs                                  27
      name.rs                                217
      oop.rs                                 274
      ownership.rs                           107
      pattern.rs                              69
      simd.rs                                149
      target.rs                               64
      tuple.rs                                46
      types.rs                               414
      unsupported.rs                         144
  hir_analyses/                            32710  (174 fichiers)
    access_bytes.rs                          178
    address_taken.rs                         214
    arena_usage.rs                            43
    bounds_dom.rs                            368
    buf_count.rs                              65
    call_effects.rs                          105
    call_graph.rs                             66
    cold_fn.rs                               220
    ctor_init.rs                             228
    div_facts.rs                             159
    div_guard.rs                             110
    enumerated_calls.rs                      261
    hash_key_usage.rs                         92
    inline_decision.rs                       197
    inline_expansion.rs                      141
    intrinsic_lowering.rs                     38
    len_source.rs                            222
    length_narrowing.rs                       96
    load_abi_attrs.rs                        228
    loop_invariant_divisor.rs                248
    loop_shape.rs                            104
    main_signature.rs                         19
    malloc_check_downgrade.rs                 90
    may_throw.rs                             218
    mod.rs                                   141
    mul_induction.rs                         264
    nofree.rs                                314
    nonneg_facts.rs                          211
    nonneg_params.rs                         385
    param_abi_attrs.rs                       413
    param_ref_attrs.rs                       524
    positive_range.rs                        121
    purity.rs                                400
    purity_compose.rs                        115
    return_summary.rs                        180
    returns_owned_string.rs                  215
    rtti_layout.rs                           180
    scalar_signedness.rs                     117
    schedule.rs                              674
    shared_weak_usage.rs                      91
    subclass_closure.rs                      174
    tail_call.rs                             129
    tail_expr.rs                              69
    template_body.rs                          64
    trait_box_synth.rs                        33
    trait_dispatch_rows.rs                    99
    trait_impl_closure.rs                     51
    trip_count.rs                            142
    zero_init.rs                             101
    alloc_routing/                           637  (3 fichiers)
      mod.rs                                 240
      strategy.rs                            397
      tests.rs                               381  [test]
    assume_utility/                          574  (4 fichiers)
      inert.rs                                60
      mod.rs                                 120
      narrow.rs                               60
      tested.rs                              334
    bounds_dom/                              353  (1 fichiers)
      sig.rs                                 353
    bounds_redundancy/                       775  (5 fichiers)
      access.rs                              107
      mod.rs                                 174
      scan.rs                                366
      spine.rs                               128
      scan/                                    0  (1 fichiers)
        tests.rs                             174  [test]
    buf_count/                                 0  (1 fichiers)
      tests.rs                               170  [test]
    ffi_string_ownership/                   1342  (5 fichiers)
      disqualify.rs                          290
      facts.rs                               257
      mod.rs                                 187
      array_elems/                           608  (2 fichiers)
        disqualify.rs                        352
        mod.rs                               256
    field_inline/                            707  (3 fichiers)
      gate.rs                                211
      mod.rs                                 160
      scan.rs                                336
    field_layout/                            314  (2 fichiers)
      mod.rs                                 201
      rank.rs                                113
    field_len/                               499  (6 fichiers)
      candidates.rs                          107
      count.rs                                31
      mod.rs                                  85
      scan.rs                                182
      stamp.rs                                94
      tests.rs                               372  [test]
    index_signedness/                        260  (3 fichiers)
      mod.rs                                  67
      nonneg.rs                              104
      stamp.rs                                89
    len_source/                                0  (1 fichiers)
      tests.rs                               179  [test]
    loop_arena_scope/                        699  (2 fichiers)
      checker.rs                             253
      mod.rs                                 446
    loop_bounds_hoist/                      2393  (13 fichiers)
      base.rs                                190
      bound_invariance.rs                     79
      exactness.rs                            70
      groups.rs                              358
      keys.rs                                171
      mod.rs                                 241
      nest.rs                                414
      scan.rs                                247
      sites.rs                               243
      unconditional.rs                       218
      verdict.rs                              71
      writes.rs                               91
      exactness/                               0  (1 fichiers)
        tests.rs                             167  [test]
    loop_unroll/                             803  (6 fichiers)
      mod.rs                                 233
      nested.rs                               60
      random_access.rs                       287
      small_unroll.rs                         24
      strided.rs                             149
      vector_main.rs                          50
    range/                                  1922  (9 fichiers)
      carry.rs                               170
      env.rs                                 119
      eval.rs                                428
      eval_pure.rs                            45
      interp.rs                              426
      jumps.rs                               109
      mod.rs                                 446
      place.rs                               111
      try_catch.rs                            68
    relational/                            11002  (53 fichiers)
      accessor_stamp.rs                       86
      cfg.rs                                 387
      cfg_types.rs                           178
      class_invariant.rs                      74
      consume.rs                             151
      decompose.rs                           443
      external_write.rs                      115
      extract.rs                             424
      fault_stamp.rs                          62
      fault_summary.rs                       105
      field_mutation.rs                      126
      flow.rs                                403
      grow.rs                                347
      grow_precondition.rs                   369
      interface.rs                           145
      invariant.rs                           450
      invariant_solve.rs                     162
      mod.rs                                 336
      nonneg.rs                              249
      place_inv.rs                            28
      positivity.rs                          275
      positivity_discharge.rs                247
      positivity_local.rs                    129
      read_solved.rs                         209
      record.rs                              117
      seed.rs                                107
      size_ctx.rs                            372
      terms.rs                               229
      trace.rs                               300
      ty_facts.rs                             72
      units.rs                               201
      whole_program.rs                       430
      width_stamp.rs                         111
      cfg/                                   571  (6 fichiers)
        expr.rs                              179
        queries.rs                           134
        shape.rs                             101
        stmt.rs                              157
        tests.rs                             153  [test]
        wire.rs                              119  [test]
      fault_lower/                          1435  (7 fichiers)
        guard.rs                             173
        kill.rs                              123
        mod.rs                               308
        recognise.rs                         259
        route.rs                             168
        splice.rs                             78
        write.rs                             326
      interproc_fault/                       471  (2 fichiers)
        call_site.rs                         172
        mod.rs                               299
      size_effect/                           582  (2 fichiers)
        derive.rs                            381
        mod.rs                               201
      whole_program/                         504  (3 fichiers)
        keys.rs                              129
        propose.rs                           259
        sites.rs                             116
    termination/                             780  (5 fichiers)
      call_edges.rs                           61
      counted_for.rs                         192
      loop_class.rs                           80
      mod.rs                                 447
      tests.rs                               523  [test]
    thread_locality/                         733  (3 fichiers)
      mod.rs                                 237
      seed.rs                                264
      stamp.rs                               232
  hir_builder/                             40907  (235 fichiers)
    declaration_visitor.rs                   117
    exports.rs                               134
    mod.rs                                   403
    module_key.rs                             46
    null_propagate.rs                        108
    null_scope.rs                            118
    rebound.rs                               116
    scope.rs                                 189
    type_propagate.rs                         88
    type_scope.rs                             95
    annotation/                              482  (6 fichiers)
      members.rs                              68
      mod.rs                                  59
      report.rs                               96
      resolve.rs                              74
      site.rs                                 73
      vocabulary.rs                          112
    bounds/                                  772  (4 fichiers)
      infer.rs                               101
      mod.rs                                 236
      propagate.rs                           166
      scope.rs                               269
    ctx/                                    1412  (10 fichiers)
      callable.rs                            118
      diagnostics.rs                         111
      function_ctx.rs                        156
      generics.rs                             78
      lower_ctx.rs                           394
      mod.rs                                  34
      narrowing.rs                           119
      options.rs                             117
      snapshot.rs                            166
      synthesis_guards.rs                    119
    expr/                                  16531  (98 fichiers)
      layout_query.rs                        154
      mod.rs                                 339
      tests.rs                               321  [test]
      thin_fn.rs                             161
      access_grp/                            907  (5 fichiers)
        access.rs                            372
        builtin_property_lowering.rs          86
        lvalue.rs                            299
        mod.rs                                13
        pointer_ops.rs                       137
      assignment/                            833  (5 fichiers)
        classify.rs                           47
        compound.rs                          250
        mod.rs                               238
        narrowing.rs                          93
        rmw.rs                               205
      binary/                               1021  (9 fichiers)
        arith.rs                             230
        bit.rs                               102
        bit_vector.rs                        120
        cmp.rs                               140
        dispatch.rs                          138
        logic.rs                              42
        mod.rs                                73
        range.rs                              84
        shift_count.rs                        92
      coerce/                               1166  (8 fichiers)
        cast_classify.rs                     197
        const_int.rs                          86
        fn_ptr_cast.rs                        63
        into_slot.rs                         188
        mod.rs                                14
        string_concat.rs                     148
        type_ops.rs                          310
        unary.rs                             160
      ctrl/                                 2128  (9 fichiers)
        catch_expr.rs                        248
        lambda.rs                            344
        lambda_capture.rs                    186
        match_type.rs                        142
        mod.rs                                93
        match_expr/                         1115  (4 fichiers)
          exhaustive.rs                      273
          mod.rs                             293
          pattern_lower.rs                   391
          pattern_variant.rs                 158
      dispatch/                             6922  (44 fichiers)
        calls_tests.rs                       635
        concurrency.rs                       148
        mod.rs                                10
        calls/                              6129  (41 fichiers)
          arg_slots.rs                       160
          async_call.rs                      112
          checked_narrow.rs                  139
          enum_ctor.rs                       141
          free_function.rs                   318
          method.rs                          349
          mod.rs                              53
          named_args.rs                      146
          primitives.rs                      130
          resolution.rs                      175
          return_ty.rs                       148
          safe_method.rs                      51
          safe_nav.rs                        149
          scoped_call.rs                     185
          shared_call.rs                     141
          shared_receiver.rs                  85
          signature.rs                       283
          static_call.rs                     220
          struct_receiver.rs                  35
          task_methods.rs                    102
          trait_dispatch.rs                  189
          trait_fallback.rs                  128
          unchecked_index.rs                 208
          weak_call.rs                        40
          word_access.rs                     168
          method/                            165  (1 fichiers)
            finish.rs                        165
          trait_box/                         524  (2 fichiers)
            mod.rs                           199
            synth.rs                         325
          vector_builtins/                  1585  (13 fichiers)
            blend.rs                          70
            convert.rs                       154
            helpers.rs                       109
            instance.rs                      196
            lane.rs                          119
            lanewise.rs                      101
            mask.rs                           55
            memory.rs                        110
            mod.rs                           178
            shape.rs                         186
            shuffle.rs                        90
            splat.rs                         101
            type_receiver.rs                 116
      leaves/                                745  (5 fichiers)
        identifier.rs                        221
        literals.rs                          159
        mod.rs                                 8
        scoped_path.rs                       300
        self_expr.rs                          57
      mem/                                  2155  (9 fichiers)
        allocation.rs                        307
        allocation_tests.rs                  113
        array_buf_binding.rs                 187
        array_concat.rs                      346
        collections.rs                       504
        ctor_check.rs                        178
        mod.rs                                16
        shared_array.rs                      105
        struct_literal.rs                    399
    function/                               1340  (9 fichiers)
      builder.rs                             363
      declared.rs                             56
      field_defaults.rs                      146
      lower_param.rs                          61
      mod.rs                                 353
      receiver.rs                            156
      throws.rs                               21
      trait_methods.rs                       135
      upsert_role.rs                          49
    int_eval/                                190  (2 fichiers)
      limits.rs                               27
      mod.rs                                 163
    passes/                                 2646  (14 fichiers)
      annotation_check.rs                     35
      class_statics.rs                        57
      field_layouts.rs                       138
      global_const_eval.rs                   217
      inheritance_check.rs                   182
      lower_decls.rs                         415
      method_tables.rs                        48
      mod.rs                                 215
      preregister_ids.rs                     435
      preregister_signatures.rs              321
      register_refusals.rs                   115
      target_filter.rs                       260
      use_tree.rs                            129
      xcrate.rs                               79
    pipeline/                               1111  (6 fichiers)
      checks_schedule.rs                     257
      front.rs                               258
      mod.rs                                  14
      orchestrate.rs                         445
      support.rs                              48
      whole_order.rs                          89
    stdlib_class/                           6814  (34 fichiers)
      body_remap.rs                          163
      ctor_shape.rs                          118
      definition.rs                          103
      free_function.rs                       216
      generic_template.rs                    326
      handle_verdict.rs                      157
      mod.rs                                 201
      native_fn.rs                           181
      register.rs                            352
      register_methods.rs                    114
      synthesize.rs                          437
      synthesize_const.rs                     72
      synthesize_struct.rs                   148
      synthesize_trait.rs                    223
      type_ref.rs                            203
      instantiate/                          3800  (19 fichiers)
        args.rs                              126
        body_subst.rs                         90
        bounds.rs                            288
        element_ownership.rs                 265
        element_reclaim.rs                   385
        free_fn.rs                           189
        match_type_fold.rs                   135
        method_clone.rs                      317
        mint.rs                               97
        mod.rs                               422
        queries.rs                            75
        respecialise.rs                       64
        slot_ownership.rs                    118
        subst.rs                             204
        table_rebuild.rs                      79
        when_materialise.rs                  118
        fuse_entries/                        828  (3 fichiers)
          mod.rs                             262
          rewrite.rs                         390
          verify.rs                          176
    stmt/                                   2144  (11 fichiers)
      block.rs                               115
      destructure.rs                         182
      exceptions.rs                          246
      if_stmt.rs                              80
      loops.rs                               345
      misc.rs                                179
      mod.rs                                 222
      release_slot.rs                        135
      return_stmt.rs                          73
      var_decl.rs                            341
      loops/                                 226  (1 fichiers)
        for_of_array.rs                      226
    synth_dtor/                             1234  (5 fichiers)
      field_cleanup.rs                       300
      mod.rs                                 316
      owned_string_fields.rs                 245
      plan.rs                                216
      stamp.rs                               157
    synthesis/                               529  (2 fichiers)
      mod.rs                                 279
      referenced_types.rs                    250
    tables/                                  562  (2 fichiers)
      mod.rs                                 404
      signatures.rs                          158
    type_def/                               2835  (15 fichiers)
      alias.rs                                20
      class.rs                               289
      class_inherit.rs                       168
      class_methods.rs                       284
      enum_.rs                               262
      field_default.rs                       191
      layout.rs                               74
      layout_decl.rs                          65
      mod.rs                                 136
      struct_.rs                             135
      supertypes.rs                           90
      trait_def.rs                           318
      trait_default.rs                       406
      trait_default_value.rs                 239
      when_methods.rs                        158
    types/                                   702  (5 fichiers)
      mod.rs                                 280
      named_refs.rs                           68
      names.rs                                63
      resolve_ctx.rs                         291
      tests.rs                               277  [test]
    util/                                      3  (1 fichiers)
      mod.rs                                   3
    visibility/                              186  (1 fichiers)
      mod.rs                                 186
  hir_checks/                               7752  (50 fichiers)
    aggregate_equality.rs                    164
    allocation_count.rs                      109
    async_check.rs                           346
    catalogued_import.rs                     149
    closeable_check.rs                       304
    closure_capture.rs                        79
    double_await.rs                          380
    enum_payload.rs                           45
    exception_check.rs                       382
    exception_taxonomy.rs                    100
    extern_layout.rs                         224
    harness.rs                                28
    main_present.rs                           39
    mod.rs                                    64
    nullable_repr.rs                         139
    range_check.rs                            78
    return_type.rs                           105
    trait_conformance.rs                     416
    trait_field_gate.rs                       95
    trait_handle_dispatch.rs                 148
    type_circuit.rs                           92
    unsupported_features.rs                  158
    value_trait_use.rs                       114
    zero_init_owner.rs                        93
    ctor_field_init/                         560  (4 fichiers)
      fields.rs                               64
      mod.rs                                  90
      no_constructor.rs                       53
      walk.rs                                353
    flow/                                    942  (8 fichiers)
      bare_return.rs                          32
      bool_condition.rs                       67
      break_continue.rs                      132
      mod.rs                                  62
      reachable_return.rs                     34
      definite_assignment/                   615  (3 fichiers)
        assign_target.rs                      37
        collect.rs                           144
        mod.rs                               434
    ownership/                              2399  (14 fichiers)
      borrow_escape.rs                       381
      mod.rs                                  56
      mutate.rs                               55
      projection.rs                           47
      receiver_move.rs                       168
      receiver_mut.rs                        150
      flow/                                 1542  (8 fichiers)
        diagnostics.rs                       273
        mod.rs                               110
        state.rs                             254
        tracker.rs                            87
        walk/                                818  (4 fichiers)
          branches.rs                        141
          expr.rs                            309
          mod.rs                              95
          stmt.rs                            273
  hir_passes/                              30160  (137 fichiers)
    abs_idiom.rs                             341
    const_fold.rs                            396
    container_acquire.rs                     282
    dce.rs                                   150
    local_nullability.rs                     300
    materialize_temps.rs                     357
    mod.rs                                   146
    own_arg_temps.rs                         230
    param_nullability.rs                     199
    param_rc_convention.rs                   185
    peephole.rs                              401
    pipeline.rs                              373
    prim_bound_dispatch.rs                    79
    refcount_balance.rs                      407
    return_widening.rs                        89
    safe_field_narrow.rs                      83
    strength_reduce.rs                       397
    transform.rs                             220
    array_idioms/                           1605  (7 fichiers)
      alias.rs                               254
      array_move.rs                          175
      calloc_elision.rs                      195
      fission.rs                             167
      for_loop.rs                            123
      mod.rs                                 289
      recognise.rs                           402
    async_lowering/                         1837  (7 fichiers)
      extract.rs                              93
      frame.rs                               168
      mod.rs                                 264
      normalize.rs                           289
      release_nulling.rs                     267
      rewrite.rs                             292
      segments.rs                            464
    auto_vectorize/                         1680  (6 fichiers)
      bounds.rs                              176
      emit.rs                                450
      legality.rs                             97
      mod.rs                                 442
      node.rs                                104
      reduce.rs                              411
    branch_outline/                          731  (5 fichiers)
      extract.rs                             248
      mod.rs                                  29
      pass.rs                                 48
      region.rs                              406
      tests.rs                               280  [test]
    cse/                                     762  (3 fichiers)
      key.rs                                 212
      mod.rs                                 386
      writes.rs                              164
    ctor_inline/                             473  (2 fichiers)
      mod.rs                                 397
      substitute.rs                           76
    drop_insertion/                         8184  (37 fichiers)
      acquisition.rs                         242
      block_tail.rs                          196
      borrow_alias.rs                         63
      classify.rs                            134
      closure_env.rs                         146
      collectors.rs                          430
      driver.rs                              426
      elem_ownership.rs                      450
      emit_dec.rs                            222
      explicit_free.rs                       155
      field_plan.rs                          323
      field_store.rs                         318
      first_store.rs                         143
      handle_decl.rs                         337
      handle_return.rs                       118
      handle_stmt.rs                         282
      local_cfg.rs                           386
      local_flow.rs                          247
      local_reclaim.rs                       433
      mod.rs                                 177
      moved_out.rs                           348
      own_params.rs                          280
      owned_object.rs                         43
      realias.rs                             241
      reclaimable_ty.rs                       75
      release.rs                             408
      returns_fresh.rs                       349
      scope.rs                                87
      sole_use_temps.rs                      109
      terminates.rs                           28
      test_support.rs                        145  [test]
      tests.rs                              1379  [test]
      transferred.rs                          86  [test]
      unwind_reach.rs                        174
      walker.rs                              312
      walker_ops.rs                          392
      withheld.rs                            110
    escape/                                 2516  (14 fichiers)
      mod.rs                                 174
      origin.rs                              144
      owned_stack.rs                         248
      owned_util.rs                          109
      promoter.rs                            163
      seal.rs                                164
      stamp.rs                                63
      tests.rs                              1331  [test]
      arena/                                 863  (4 fichiers)
        escape.rs                            622
        frame_util.rs                         25
        mod.rs                                97
        promote.rs                           119
      collector/                             588  (2 fichiers)
        mod.rs                               240
        walk.rs                              348
    factory_inline/                          287  (1 fichiers)
      mod.rs                                 287
    gather_prefetch/                         780  (4 fichiers)
      declared.rs                             66
      mod.rs                                 373
      recognise.rs                           341
      tests.rs                              1022  [test]
    inline_trivial/                          422  (2 fichiers)
      mod.rs                                 369
      substitute.rs                           53
    licm/                                    857  (3 fichiers)
      invariance.rs                          445
      load_hoist.rs                           48
      mod.rs                                 364
    monotonic_break/                         499  (3 fichiers)
      mod.rs                                 198
      pattern.rs                             237
      rewrite.rs                              64
    peephole/                                601  (4 fichiers)
      bool_literal.rs                         89
      narrow.rs                              288
      three_way.rs                           139
      vector.rs                               85
    realloc_idiom/                           836  (4 fichiers)
      mod.rs                                 269
      places.rs                              281
      recognise.rs                           286
      tests.rs                               968  [test]
    self_tail_call/                          748  (2 fichiers)
      mod.rs                                 445
      rewrite.rs                             303
    slot_class/                              179  (2 fichiers)
      mod.rs                                  92
      mutation_visitor.rs                     87
    transforms_schedule/                     581  (3 fichiers)
      mod.rs                                 234
      post_check.rs                          214
      pre_check.rs                           133
    uninit_alloc/                            524  (3 fichiers)
      detect.rs                              196
      local_uses.rs                          198
      mod.rs                                 130
    upsert_idiom/                           1423  (7 fichiers)
      inert.rs                               151
      mod.rs                                 350
      recognise.rs                           216
      roles.rs                               195
      shape.rs                               163
      slot_preserving.rs                     348
      tests.rs                              1020  [test]
  pass/                                      339  (4 fichiers)
    facts.rs                                 119
    mod.rs                                    40
    report.rs                                 35
    watch.rs                                 145
  pretty/                                   1651  (7 fichiers)
    mod.rs                                   157
    hir_dump/                               1494  (6 fichiers)
      decisions.rs                           102
      expr.rs                                566
      loops.rs                               102
      mod.rs                                 304
      ops.rs                                  45
      stmt.rs                                375
  tests/                                    8902  (37 fichiers)
    array_literal_element_width.rs           325
    async_handle_move.rs                      88
    auto_vectorize_const_global_bound.rs      79
    enum_payload_coercion.rs                  74
    enumerated_calls.rs                      103
    error_cases.rs                           386
    escape_stamp.rs                           94
    extern_layout.rs                         157
    field_inline.rs                          349
    invariants.rs                            683
    local_nullability.rs                     402
    loop_hoist_displaced.rs                  434
    loop_hoist_purity.rs                     163
    mod.rs                                   165
    param_alias_release.rs                   297
    pipeline_gating.rs                        64
    relational_class_invariant_stamp.rs      313
    relational_consume.rs                    208
    relational_interproc.rs                  153
    relational_invariant.rs                  568
    relational_whole_program.rs              228
    relational_write_shape.rs                300
    same_frame_try_release.rs                 73
    stdlib_factory_release.rs                 55
    store_consume.rs                         289
    strict_errors.rs                         167
    super_call_self_attrs.rs                  87
    workspace.rs                             271
    core/                                   2327  (9 fichiers)
      control_flow.rs                        225
      declarations.rs                        442
      error_cases.rs                         286
      imports.rs                             249
      mod.rs                                  25
      operators.rs                           155
      scope.rs                               124
      simd.rs                                661
      types.rs                               160
```

### `axle_hir_facts` — the shared fact layer

The derivations several pass families read. Its membership rule is on its
[README](../../../crates/2-sema/axle_hir_facts/README.md).

```
src/
  lib.rs                                      66
  test_support.rs                             40
  call/                                      682  (5 fichiers)
    edge.rs                                   87
    from_hir.rs                              232
    mod.rs                                    19
    param_index.rs                           146
    resolve.rs                               198
  cfg/                                       555  (3 fichiers)
    descent.rs                               391
    mod.rs                                    15
    unwind.rs                                149
  int/                                       305  (4 fichiers)
    const_eval.rs                            126
    mod.rs                                    38
    transfers.rs                             106
    ty_range.rs                               35
  loops/                                     840  (5 fichiers)
    canon.rs                                 262
    counted.rs                               302
    cursor.rs                                247
    mod.rs                                    29
    tests.rs                                 289  [test]
  ownership/                                2387  (12 fichiers)
    escape.rs                                104
    mod.rs                                    42
    rc.rs                                    141
    reclaim.rs                               362
    retention.rs                             428
    strings.rs                               110
    param/                                  1139  (5 fichiers)
      keep.rs                                223
      mod.rs                                  22
      store_away.rs                          423
      capture/                               471  (2 fichiers)
        mod.rs                               192
        walk.rs                              279
    retention/                                61  (1 fichiers)
      testing.rs                              61
  place/                                     650  (8 fichiers)
    addr_taken.rs                             79
    alias.rs                                 132
    counts.rs                                 54
    index.rs                                 127
    mod.rs                                    39
    receiver.rs                               74
    root.rs                                   60
    writes.rs                                 85
```
