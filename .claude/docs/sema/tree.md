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
- **A table row is not a unit of work.** Rows range from 64 lines
  (`buf_count`) to 10 892 lines and 52 files (`relational`), and a row's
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
program, and `slot_preserving` sits under `hir_passes/idioms/upsert_idiom/`, its one
reader.

## Volumetrics

`axle_sema` alone; the shared fact layer is counted separately below. Every
number on this page is **production lines** — a file's total minus every
`#[cfg(test)]` module, with a file its parent declares under
`#[cfg(test)] mod …` listed whole and marked `[test]`. The rows below are read
off the [full tree](#full-tree), which is generated and gated by
[`axle_doccheck`](../../../crates/7-dev/axle_doccheck/README.md); they are a
summary of it and are still written by hand.

| Directory | Lines | Files | Role |
|---|---:|---:|---|
| `hir_analyses/` | 31 446 | 196 | Derive-and-stamp passes. Supplies the 55-row analyses table. |
| `hir_passes/` | 28 580 | 149 | HIR-rewriting passes. Supplies the two transform tables, six rows of the check table, one row of the analyses table, and four hand-placed steps. |
| `hir_builder/` | 40 150 | 246 | AST → HIR lowering, id tables, stdlib synthesis, generic instantiation, **and** the pipeline orchestrator. |
| `hir_checks/` | 7 987 | 56 | Diagnostic-only walkers. Supplies 20 rows of the check table and 2 post-analyses steps. |
| `tests/` (in `src/`) | 8 934 | 37 | Crate-internal integration tests, incl. `invariants.rs`. |
| `error/` | 4 004 | 25 | `SemanticError`, `ErrorCode`, the `msg::*` factories (CONV-008). |
| `pretty/` | 1 646 | 7 | `pretty_type` (CONV-009) + the HIR dump. |
| `assignability/` | 619 | 2 | The assignability relation, shared by lowering and the checks. |
| `pass/` | 339 | 4 | The Axle half of the kernel's pass driver: the invalidation domain (`facts`), the schedule's diagnostic sink (`report`), the ran/changed observer (`watch`). Read by all three schedule tables, owned by none. |
| `tests/` (crate root) | 2 063 | 6 | `invariants.rs`, `samples.rs`, `generics.rs`, `node_id_uniqueness.rs`, `transform_independence.rs`, `support/`. |

The ten largest single files of `src/`, by the same production-line measure —
the files CONV-017's cap is about, so this ranking and
`axle_internal_lint`'s organic allowlist name one population. Every path is
written from the repository root, so `axle_doccheck` resolves it — a
crate-relative spelling starting at `tests/` reads as a repository path and
resolves to nothing. Test code in its own right is left out however long it is:
a file under a `tests/` directory, a `tests.rs`, a `*_tests.rs`.

| Lines | File |
|---:|---|
| 631 | `crates/2-sema/axle_sema/src/error/code.rs` |
| 568 | `crates/2-sema/axle_sema/src/hir_passes/memory/escape/arena/escape.rs` |
| 563 | `crates/2-sema/axle_sema/src/pretty/hir_dump/expr.rs` |
| 538 | `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs` |
| 498 | `crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs` |
| 486 | `crates/2-sema/axle_sema/src/hir_analyses/abi/param_ref_attrs.rs` |
| 450 | `crates/2-sema/axle_sema/src/hir_passes/loops/auto_vectorize/emit.rs` |
| 447 | `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/segments.rs` |
| 447 | `crates/2-sema/axle_sema/src/hir_passes/loops/licm/invariance.rs` |
| 439 | `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/domain/decompose.rs` |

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
| 14 | post-check transforms | 15 | `Pipeline` (`post_check::post_check_schedule`) | ✅ per row |
| 15 | analyses | 55 | `Pipeline` (`hir_analyses::schedule`) | ✅ per row |
| 16 | `assert_invariants` (debug) then `value_trait_use` + `trait_field_gate` + `trait_handle_dispatch` | 4 | hand | ❌ |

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

### Stage 15 — analyses (55 rows)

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
malloc_check_downgrade · assume_utility · access_bytes · hash_key_usage
```

Three rows rewrite the HIR rather than only stamping it — `realloc_idiom` (whose
body lives in `hir_passes`), `fault_lower`, and `trait_box_synth` — and are built
from `RewritePass` so they declare what they destroy; all three answer
`FactSet::NONE`, each for a reason written at its row. The other fifty-two are a
`StampPass`, whose set is empty by construction and has nothing to declare.

Eighteen rows carry `optional(…)` and are skipped at `-O0`. Flipping an
`AnalysesRun` bit is *not* what decides that: three bitless rows are mandatory
(`len_source`, `buf_count`, `trait_box_synth`), each for a different reason, and
`len_source` is the one that had to be found by running the programs.

`relational` is one row and 10 892 lines across 52 files, with its own internal
sub-pass order held in code rather than in a table. It is the heaviest row of
the analyses phase by a wide margin: on a mid-sized example it accounts for more
than half of total sema time.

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
`on_ran`, a `PassObserver`, and driver-applied invalidation.

**Invalidation** is live, over one fact. `Inv` is
`axle_sema::pass::facts::FactSet`, and `SemaFact::DropPlan` carries what has actually
gone stale: the scope-exit cleanups match the allocations they were chosen for.
`drop_insertion` publishes it through its row's `on_ran`; the six rows that
move where a binding's storage lives (`const_fold`, `array_idioms`,
`factory_inline`, `ctor_inline`, `escape_analyse`, `escape_promote`) declare it
destroyed; the driver applies. Run one of them after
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
differential guards hold it to its word. Of the 55 analyses rows, the 37 mandatory
ones declare `Lower`; the 18 wrapped in `optional(…)` declare `Optimise` and are
held to that claim by the same two guards.

## Observability

Two tiers, per [`analyses/decision-journal.md`](analyses/decision-journal.md):

- **`Profiler`** (`axle build --verbose`) — one row per scheduled pass plus the
  hand-placed steps that carry a `timed(...)` call. Four steps carry none
  (stages 11–13, 16).
- **`pass::watch::observer`** — a decision-field fingerprint before and after
  every row of every table, reported into the decision journal as
  "ran / changed nothing / gated out". It sees only scheduled rows, so the
  ten hand-placed steps are outside it.

`AnalysesRun` carries 38 bits, 36 of which `HirProgram::assert_analyses_ran`
requires in debug builds. The two it does not — `accessor_shape`,
`class_invariants` — are the optional rows' bits, which is why "is the bit
asserted" is no more a tier heuristic than "does the row have a bit". Four are
set by hand inside a pass body rather than through a schedule row's `flips =`
hook: `ffi_string_ownership`, `returns_owned_string`
(both outside any schedule), `accessor_shape`, `class_invariants`.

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

The analyses honour the floor too: 18 of the 55 rows carry `optional(…)` and are
skipped at `-O0`, each because its own comment states the conservative default
its absent stamp leaves behind. The rows it skips are the heavy ones, so the
floor's run is substantially shorter — which matters less for speed than for
what the instrument can answer: a floor that still ran the bounds-elision
analyses could not bisect a bug one of them caused.

The 37 that stay mandatory include two whose "no `AnalysesRun` bit" reads like
optionality and is not: `buf_count` prunes a stale count whose survival
*un-guards* an overrun, and `trait_box_synth` materialises the dispatch rows a
primitive coerced to a trait needs. `len_source` joined them the hard way —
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
`relational/graph/cfg.rs` + `relational/graph/cfg/`, `len_source.rs` + `len_source/tests.rs`,
`buf_count.rs` + `buf_count/tests.rs`, `relational/interproc/whole_program.rs` + dir).
A search for `mod.rs` under a pass directory therefore does not always find its
entry point.

## Full tree

Generated, and gated: [`axle_doccheck`](../../../crates/7-dev/axle_doccheck/README.md)
regenerates these blocks from the tree and fails when the page and the tree
disagree, so a file added or a body grown cannot leave them behind. Regenerate
with `cargo run -p axle_doccheck -- --write`.

A number is the file's production lines. `[test]` marks a file its parent
declares under `#[cfg(test)] mod …` — whole-cloth test code that the boundary
scanner cannot see from inside, listed with its raw lines so its size is
visible without being counted as production. Files come first in name order,
then subdirectories.

```
src/
  lib.rs                                      79
  assignability/                             619  (2 fichiers)
    mod.rs                                   286
    rules.rs                                 333
  error/                                    4013  (25 fichiers)
    code.rs                                  631
    diag.rs                                  162
    mod.rs                                    22
    msg/                                    3198  (22 fichiers)
      access.rs                              245
      annotation.rs                          229
      arith.rs                               123
      async_rules.rs                          49
      bounds.rs                               49
      concurrency.rs                          99
      exception.rs                            97
      flow.rs                                364
      globals.rs                              19
      internal.rs                            187
      layout.rs                              138
      memory.rs                               76
      mod.rs                                  27
      name.rs                                217
      oop.rs                                 284
      ownership.rs                           112
      pattern.rs                              69
      simd.rs                                148
      target.rs                               64
      tuple.rs                                46
      types.rs                               412
      unsupported.rs                         144
  hir_analyses/                            32012  (198 fichiers)
    mod.rs                                   121
    schedule.rs                              552
    abi/                                    1116  (5 fichiers)
      load_abi_attrs.rs                      228
      main_signature.rs                       19
      mod.rs                                   8
      param_abi_attrs.rs                     375
      param_ref_attrs.rs                     486
    arithmetic/                             1720  (13 fichiers)
      div_guard.rs                           108
      loop_invariant_divisor.rs              239
      mod.rs                                  16
      nonneg_params.rs                       329
      positive_range.rs                      110
      scalar_signedness.rs                   111
      assume_utility/                        547  (4 fichiers)
        inert.rs                              60
        mod.rs                               107
        narrow.rs                             56
        tested.rs                            324
      index_signedness/                      260  (3 fichiers)
        mod.rs                                67
        nonneg.rs                            104
        stamp.rs                              89
    bounds/                                14103  (78 fichiers)
      bounds_dom.rs                          315
      mod.rs                                  15
      bounds_dom/                            353  (1 fichiers)
        sig.rs                               353
      bounds_redundancy/                     739  (5 fichiers)
        access.rs                            107
        mod.rs                               147
        scan.rs                              357
        spine.rs                             128
        scan/                                  0  (1 fichiers)
          tests.rs                           175  [test]
      range/                                1915  (11 fichiers)
        carry.rs                             166
        collect.rs                           146
        ctx.rs                               173
        env.rs                               123
        eval.rs                              407
        eval_pure.rs                          45
        interp.rs                            413
        jumps.rs                             109
        mod.rs                               154
        place.rs                             111
        try_catch.rs                          68
      relational/                          10766  (59 fichiers)
        mod.rs                               334
        trace.rs                             298
        container/                          1367  (6 fichiers)
          grow.rs                            344
          grow_precondition.rs               369
          mod.rs                              15
          positivity.rs                      268
          positivity_discharge.rs            247
          positivity_local.rs                124
        dataflow/                           1121  (6 fichiers)
          flow.rs                            373
          mod.rs                              14
          nonneg.rs                          236
          read_solved.rs                     199
          units.rs                           188
          width_stamp.rs                     111
        domain/                              752  (4 fichiers)
          decompose.rs                       439
          mod.rs                              12
          terms.rs                           229
          ty_facts.rs                         72
        fault/                              1990  (11 fichiers)
          fault_summary.rs                   105
          mod.rs                              12
          fault_lower/                      1424  (7 fichiers)
            guard.rs                         171
            kill.rs                          123
            mod.rs                           303
            recognise.rs                     259
            route.rs                         164
            splice.rs                         78
            write.rs                         326
          interproc_fault/                   449  (2 fichiers)
            call_site.rs                     168
            mod.rs                           281
        graph/                              1740  (12 fichiers)
          cfg.rs                             363
          cfg_types.rs                       178
          extract.rs                         419
          mod.rs                              14
          record.rs                          117
          seed.rs                             89
          cfg/                               560  (6 fichiers)
            expr.rs                          177
            queries.rs                       133
            shape.rs                         101
            stmt.rs                          149
            tests.rs                         153  [test]
            wire.rs                          119  [test]
        interproc/                          2078  (10 fichiers)
          accessor_stamp.rs                   86
          interface.rs                       145
          mod.rs                              15
          size_ctx.rs                        370
          whole_program.rs                   391
          size_effect/                       576  (2 fichiers)
            derive.rs                        375
            mod.rs                           201
          whole_program/                     495  (3 fichiers)
            keys.rs                          129
            propose.rs                       250
            sites.rs                         116
        invariant/                          1086  (8 fichiers)
          class_invariant.rs                  74
          consume.rs                         150
          external_write.rs                  110
          field_mutation.rs                  124
          invariant.rs                       411
          invariant_solve.rs                 160
          mod.rs                              29
          place_inv.rs                        28
    dispatch/                                632  (8 fichiers)
      inline_decision.rs                     183
      intrinsic_lowering.rs                   34
      mod.rs                                  15
      subclass_closure.rs                    151
      template_body.rs                        64
      trait_box_synth.rs                      38
      trait_dispatch_rows.rs                  96
      trait_impl_closure.rs                   51
    effects/                                2138  (15 fichiers)
      arena_usage.rs                          43
      call_effects.rs                        105
      cold_fn.rs                             220
      may_throw.rs                           189
      mod.rs                                  17
      nofree.rs                              278
      purity.rs                              349
      tail_call.rs                           126
      tail_expr.rs                            69
      termination/                           742  (6 fichiers)
        call_edges.rs                         61
        counted_for.rs                       192
        loop_class.rs                         80
        mod.rs                               183
        tests.rs                             523  [test]
        walker.rs                            226
    layout/                                 1359  (9 fichiers)
      access_bytes.rs                        178
      hash_key_usage.rs                       92
      mod.rs                                  13
      rtti_layout.rs                         152
      field_inline/                          638  (3 fichiers)
        gate.rs                              206
        mod.rs                               122
        scan.rs                              310
      field_layout/                          286  (2 fichiers)
        mod.rs                               173
        rank.rs                              113
    length/                                 1116  (13 fichiers)
      buf_count.rs                            64
      len_source.rs                          187
      length_narrowing.rs                     96
      mod.rs                                  13
      buf_count/                               0  (1 fichiers)
        tests.rs                             170  [test]
      field_len/                             756  (7 fichiers)
        candidates.rs                        107
        constructors.rs                      185
        count.rs                              80
        mod.rs                                69
        scan.rs                              221
        stamp.rs                              94
        tests.rs                             575  [test]
      len_source/                              0  (1 fichiers)
        tests.rs                             178  [test]
    loops/                                  3435  (22 fichiers)
      loop_shape.rs                          104
      mod.rs                                  12
      trip_count.rs                          139
      loop_bounds_hoist/                    2385  (13 fichiers)
        base.rs                              190
        bound_invariance.rs                   79
        exactness.rs                          72
        groups.rs                            358
        keys.rs                              171
        mod.rs                               236
        nest.rs                              414
        scan.rs                              242
        sites.rs                             243
        unconditional.rs                     218
        verdict.rs                            71
        writes.rs                             91
        exactness/                             0  (1 fichiers)
          tests.rs                           167  [test]
      loop_unroll/                           795  (6 fichiers)
        mod.rs                               227
        nested.rs                             58
        random_access.rs                     287
        small_unroll.rs                       24
        strided.rs                           149
        vector_main.rs                        50
    memory/                                 4329  (24 fichiers)
      address_taken.rs                       208
      ctor_init.rs                           200
      malloc_check_downgrade.rs               90
      mod.rs                                  20
      returns_owned_string.rs                225
      shared_weak_usage.rs                    91
      string_accumulator.rs                  234
      zero_init.rs                            85
      alloc_routing/                         613  (3 fichiers)
        mod.rs                               231
        strategy.rs                          382
        tests.rs                             379  [test]
      ffi_string_ownership/                 1181  (5 fichiers)
        disqualify.rs                        252
        facts.rs                             248
        mod.rs                               162
        array_elems/                         519  (2 fichiers)
          disqualify.rs                      314
          mod.rs                             205
      loop_arena_scope/                      686  (5 fichiers)
        annotate.rs                          138
        checker.rs                           222
        mod.rs                                91
        origin.rs                            235
        tests.rs                             683  [test]
      thread_locality/                       696  (3 fichiers)
        mod.rs                               208
        seed.rs                              259
        stamp.rs                             229
    shared/                                 1391  (9 fichiers)
      call_graph.rs                           66
      div_facts.rs                           166
      enumerated_calls.rs                    251
      inline_expansion.rs                    143
      mod.rs                                  18
      mul_induction.rs                       250
      nonneg_facts.rs                        204
      purity_compose.rs                      115
      return_summary.rs                      178
  hir_builder/                             40294  (247 fichiers)
    api.rs                                   379
    declaration_visitor.rs                   117
    mod.rs                                    58
    module_key.rs                             46
    rebound.rs                               116
    scope.rs                                 189
    annotation/                              506  (6 fichiers)
      members.rs                              68
      mod.rs                                  57
      report.rs                              108
      resolve.rs                              74
      site.rs                                 80
      vocabulary.rs                          119
    bounds/                                  723  (4 fichiers)
      infer.rs                                87
      mod.rs                                 206
      propagate.rs                           166
      scope.rs                               264
    ctx/                                    1439  (11 fichiers)
      callable.rs                            111
      crate_ctx.rs                            85
      diagnostics.rs                         111
      function_ctx.rs                        156
      generics.rs                             78
      lower_ctx.rs                           351
      mod.rs                                  26
      options.rs                             117
      scope_doors.rs                         119
      snapshot.rs                            166
      synthesis_guards.rs                    119
    expr/                                  16403  (102 fichiers)
      layout_query.rs                        154
      mod.rs                                 335
      tests.rs                               321  [test]
      thin_fn.rs                             145
      access_grp/                            884  (5 fichiers)
        access.rs                            369
        builtin_property_lowering.rs          86
        lvalue.rs                            299
        mod.rs                                13
        pointer_ops.rs                       117
      assignment/                            803  (5 fichiers)
        classify.rs                           47
        compound.rs                          247
        mod.rs                               220
        narrowing.rs                          93
        rmw.rs                               196
      binary/                                989  (9 fichiers)
        arith.rs                             214
        bit.rs                                95
        bit_vector.rs                        120
        cmp.rs                               134
        dispatch.rs                          138
        logic.rs                              42
        mod.rs                                73
        range.rs                              81
        shift_count.rs                        92
      coerce/                               1108  (8 fichiers)
        cast_classify.rs                     185
        const_int.rs                          86
        fn_ptr_cast.rs                        63
        into_slot.rs                         182
        mod.rs                                14
        string_concat.rs                     144
        type_ops.rs                          279
        unary.rs                             155
      ctrl/                                 2068  (9 fichiers)
        catch_expr.rs                        240
        lambda.rs                            331
        lambda_capture.rs                    186
        match_type.rs                        141
        mod.rs                                93
        match_expr/                         1077  (4 fichiers)
          exhaustive.rs                      270
          mod.rs                             267
          pattern_lower.rs                   382
          pattern_variant.rs                 158
      dispatch/                             7086  (48 fichiers)
        calls_tests.rs                       673
        concurrency.rs                       148
        mod.rs                                10
        calls/                              6255  (45 fichiers)
          method.rs                          328
          mod.rs                              47
          args/                              930  (6 fichiers)
            arg_slots.rs                     160
            mod.rs                            23
            named_args.rs                    146
            resolution.rs                    175
            return_ty.rs                     148
            signature.rs                     278
          intrinsics/                       2652  (22 fichiers)
            async_call.rs                    112
            checked_narrow.rs                139
            mod.rs                            25
            primitives.rs                    130
            shared_call.rs                   156
            task_methods.rs                  102
            unchecked_index.rs               199
            weak_call.rs                      40
            word_access.rs                   168
            vector_builtins/                1581  (13 fichiers)
              blend.rs                        70
              convert.rs                     154
              helpers.rs                     109
              instance.rs                    196
              lane.rs                        119
              lanewise.rs                    101
              mask.rs                         55
              memory.rs                      110
              mod.rs                         178
              shape.rs                       186
              shuffle.rs                      90
              splat.rs                       101
              type_receiver.rs               112
          method/                            701  (6 fichiers)
            finish.rs                        162
            safe_method.rs                    50
            safe_nav.rs                      149
            shared_receiver.rs                85
            static_call.rs                   220
            struct_receiver.rs                35
          path/                              656  (4 fichiers)
            enum_ctor.rs                     141
            free_function.rs                 318
            mod.rs                            12
            scoped_call.rs                   185
          traits/                            941  (5 fichiers)
            mod.rs                            13
            trait_dispatch.rs                184
            trait_fallback.rs                128
            trait_box/                       616  (2 fichiers)
              mod.rs                         291
              synth.rs                       325
      leaves/                                734  (5 fichiers)
        identifier.rs                        213
        literals.rs                          159
        mod.rs                                 8
        scoped_path.rs                       297
        self_expr.rs                          57
      mem/                                  2097  (9 fichiers)
        allocation.rs                        279
        allocation_tests.rs                  113
        array_buf_binding.rs                 187
        array_concat.rs                      338
        collections.rs                       498
        ctor_check.rs                        168
        mod.rs                                16
        shared_array.rs                      105
        struct_literal.rs                    393
    function/                               1268  (9 fichiers)
      builder.rs                             358
      declared.rs                             61
      field_defaults.rs                      146
      lower_param.rs                          61
      mod.rs                                 281
      receiver.rs                            156
      throws.rs                               21
      trait_methods.rs                       135
      upsert_role.rs                          49
    int_eval/                                183  (2 fichiers)
      limits.rs                               27
      mod.rs                                 156
    narrowing/                               434  (5 fichiers)
      mod.rs                                  25
      null_propagate.rs                      108
      null_scope.rs                          118
      type_propagate.rs                       88
      type_scope.rs                           95
    passes/                                 2636  (15 fichiers)
      annotation_check.rs                     65
      class_statics.rs                        57
      field_layouts.rs                       130
      global_const_eval.rs                   210
      inheritance_check.rs                   175
      link_libs.rs                            27
      lower_decls.rs                         399
      method_tables.rs                        48
      mod.rs                                 213
      preregister_ids.rs                     431
      preregister_signatures.rs              306
      register_refusals.rs                   115
      target_filter.rs                       257
      use_tree.rs                            129
      xcrate.rs                               74
    pipeline/                               1094  (6 fichiers)
      checks_schedule.rs                     251
      front.rs                               264
      mod.rs                                  14
      orchestrate.rs                         428
      support.rs                              48
      whole_order.rs                          89
    stdlib_class/                           6533  (34 fichiers)
      body_remap.rs                          160
      ctor_shape.rs                          118
      definition.rs                          103
      free_function.rs                       213
      generic_template.rs                    331
      handle_verdict.rs                      156
      mod.rs                                 174
      native_fn.rs                           167
      register.rs                            341
      register_methods.rs                    110
      synthesize.rs                          348
      synthesize_const.rs                     72
      synthesize_struct.rs                   141
      synthesize_trait.rs                    208
      type_ref.rs                            199
      instantiate/                          3692  (19 fichiers)
        args.rs                              119
        body_subst.rs                         90
        bounds.rs                            286
        element_ownership.rs                 246
        element_reclaim.rs                   383
        free_fn.rs                           176
        match_type_fold.rs                   135
        method_clone.rs                      282
        mint.rs                               97
        mod.rs                               409
        queries.rs                            75
        respecialise.rs                       64
        slot_ownership.rs                    118
        subst.rs                             200
        table_rebuild.rs                      79
        when_materialise.rs                  118
        fuse_entries/                        815  (3 fichiers)
          mod.rs                             255
          rewrite.rs                         384
          verify.rs                          176
    stmt/                                   2107  (14 fichiers)
      block.rs                               114
      defer.rs                                15
      destructure.rs                         182
      exceptions.rs                          237
      free.rs                                 25
      if_stmt.rs                              66
      loops.rs                               342
      mod.rs                                 217
      release_slot.rs                        135
      return_stmt.rs                          67
      super_call.rs                          150
      synchronized.rs                         30
      var_decl.rs                            301
      loops/                                 226  (1 fichiers)
        for_of_array.rs                      226
    synth_dtor/                             1219  (5 fichiers)
      field_cleanup.rs                       274
      mod.rs                                 305
      owned_string_fields.rs                 280
      plan.rs                                206
      stamp.rs                               154
    synthesis/                               504  (2 fichiers)
      mod.rs                                 258
      referenced_types.rs                    246
    tables/                                  703  (4 fichiers)
      exports.rs                             135
      mod.rs                                  29
      names.rs                               290
      signatures.rs                          249
    type_def/                               2778  (15 fichiers)
      alias.rs                                20
      class.rs                               275
      class_inherit.rs                       156
      class_methods.rs                       280
      enum_.rs                               258
      field_default.rs                       180
      layout.rs                               74
      layout_decl.rs                          69
      mod.rs                                 136
      struct_.rs                             132
      supertypes.rs                           90
      trait_def.rs                           309
      trait_default.rs                       406
      trait_default_value.rs                 239
      when_methods.rs                        154
    types/                                   674  (5 fichiers)
      mod.rs                                 265
      named_refs.rs                           68
      names.rs                                63
      resolve_ctx.rs                         278
      tests.rs                               277  [test]
    util/                                      3  (1 fichiers)
      mod.rs                                   3
    visibility/                              182  (1 fichiers)
      mod.rs                                 182
  hir_checks/                               8030  (56 fichiers)
    allocation_count.rs                      109
    harness.rs                                28
    main_present.rs                           64
    mod.rs                                    48
    unsupported_features.rs                  153
    zero_init_owner.rs                        90
    concurrency/                             796  (4 fichiers)
      async_check.rs                         334
      closure_capture.rs                      79
      double_await.rs                        373
      mod.rs                                  10
    ctor_field_init/                         549  (4 fichiers)
      fields.rs                               64
      mod.rs                                  89
      no_constructor.rs                       53
      walk.rs                                343
    exceptions/                              578  (4 fichiers)
      exception_check.rs                     369
      exception_taxonomy.rs                  106
      mod.rs                                  11
      type_circuit.rs                         92
    ffi/                                     380  (3 fichiers)
      catalogued_import.rs                   149
      extern_layout.rs                       222
      mod.rs                                   9
    flow/                                   1077  (10 fichiers)
      bare_return.rs                          32
      bool_condition.rs                       65
      break_continue.rs                      124
      mod.rs                                  45
      range_check.rs                          78
      reachable_return.rs                     34
      return_type.rs                         102
      definite_assignment/                   597  (3 fichiers)
        assign_target.rs                      37
        collect.rs                           144
        mod.rs                               416
    ownership/                              3029  (16 fichiers)
      borrow_escape.rs                       349
      closeable_check.rs                     283
      mod.rs                                  40
      mutate.rs                               55
      projection.rs                           54
      receiver_move.rs                       168
      receiver_mut.rs                        150
      flow/                                 1930  (9 fichiers)
        diagnostics.rs                       427
        field_chain.rs                        96
        mod.rs                               102
        state.rs                             356
        tracker.rs                           152
        walk/                                797  (4 fichiers)
          branches.rs                        131
          expr.rs                            313
          mod.rs                              95
          stmt.rs                            258
    traits/                                  773  (5 fichiers)
      mod.rs                                  11
      trait_conformance.rs                   403
      trait_field_gate.rs                     95
      trait_handle_dispatch.rs               148
      value_trait_use.rs                     116
    types/                                   356  (4 fichiers)
      aggregate_equality.rs                  162
      enum_payload.rs                         45
      mod.rs                                  10
      nullable_repr.rs                       139
  hir_passes/                              29372  (152 fichiers)
    mod.rs                                    52
    pipeline.rs                              367
    temp_local.rs                            114
    transform.rs                             214
    branch_outline/                          718  (5 fichiers)
      extract.rs                             248
      mod.rs                                  31
      pass.rs                                 49
      region.rs                              390
      tests.rs                               280  [test]
    concurrency/                            1718  (8 fichiers)
      mod.rs                                   4
      async_lowering/                       1714  (7 fichiers)
        extract.rs                            98
        frame.rs                             166
        mod.rs                               240
        normalize.rs                         278
        release_nulling.rs                   256
        rewrite.rs                           229
        segments.rs                          447
    dispatch/                               1186  (7 fichiers)
      mod.rs                                   7
      prim_bound_dispatch.rs                  79
      ctor_inline/                           432  (2 fichiers)
        mod.rs                               356
        substitute.rs                         76
      factory_inline/                        264  (1 fichiers)
        mod.rs                               264
      inline_trivial/                        404  (2 fichiers)
        mod.rs                               351
        substitute.rs                         53
    idioms/                                 3697  (19 fichiers)
      mod.rs                                   7
      array_idioms/                         1537  (7 fichiers)
        alias.rs                             248
        array_move.rs                        169
        calloc_elision.rs                    193
        fission.rs                           150
        for_loop.rs                          122
        mod.rs                               267
        recognise.rs                         388
      realloc_idiom/                         780  (4 fichiers)
        mod.rs                               214
        places.rs                            281
        recognise.rs                         285
        tests.rs                             966  [test]
      upsert_idiom/                         1373  (7 fichiers)
        inert.rs                             151
        mod.rs                               325
        recognise.rs                         215
        roles.rs                             195
        shape.rs                             163
        slot_preserving.rs                   324
        tests.rs                            1021  [test]
    loops/                                  4393  (22 fichiers)
      mod.rs                                   9
      auto_vectorize/                       1601  (6 fichiers)
        bounds.rs                            176
        emit.rs                              450
        legality.rs                           97
        mod.rs                               383
        node.rs                              104
        reduce.rs                            391
      gather_prefetch/                       733  (4 fichiers)
        declared.rs                           64
        mod.rs                               330
        recognise.rs                         339
        tests.rs                            1021  [test]
      licm/                                  833  (3 fichiers)
        invariance.rs                        447
        load_hoist.rs                         48
        mod.rs                               338
      monotonic_break/                       456  (3 fichiers)
        mod.rs                               168
        pattern.rs                           224
        rewrite.rs                            64
      self_tail_call/                        761  (5 fichiers)
        eligibility.rs                        95
        journal.rs                            66
        mod.rs                                68
        rewrite.rs                           303
        transform.rs                         229
    memory/                                12759  (65 fichiers)
      container_acquire.rs                   260
      materialize_temps.rs                   330
      mod.rs                                  19
      own_arg_temps.rs                       206
      param_rc_convention.rs                 164
      refcount_balance.rs                    415
      drop_insertion/                       8288  (40 fichiers)
        acquisition.rs                       219
        block_tail.rs                        189
        borrow_alias.rs                       76
        classify.rs                          130
        closure_env.rs                       146
        collectors.rs                        401
        driver.rs                            447
        elem_ownership.rs                    419
        emit_dec.rs                          208
        explicit_free.rs                     152
        field_plan.rs                        309
        field_store.rs                       322
        first_store.rs                       143
        handle_decl.rs                       287
        handle_return.rs                     114
        handle_stmt.rs                       246
        local_cfg.rs                         385
        local_flow.rs                        246
        local_reclaim.rs                     396
        mod.rs                               106
        moved_out.rs                         320
        own_params.rs                        269
        owned_object.rs                       43
        realias.rs                           243
        reclaimable_ty.rs                     75
        release.rs                           390
        release_audit.rs                      73
        release_order.rs                     178
        returns_fresh.rs                     327
        scope.rs                              87
        sole_use_temps.rs                    128
        string_reclaim.rs                    200
        terminates.rs                         28
        test_support.rs                      150  [test]
        tests.rs                            1391  [test]
        transferred.rs                        89  [test]
        unwind_reach.rs                      154
        walker.rs                            351
        walker_ops.rs                        371
        withheld.rs                          110
      escape/                               2311  (14 fichiers)
        mod.rs                               147
        origin.rs                            143
        owned_stack.rs                       214
        owned_util.rs                        109
        promoter.rs                          162
        seal.rs                              163
        stamp.rs                              63
        tests.rs                            1331  [test]
        arena/                               759  (4 fichiers)
          escape.rs                          568
          frame_util.rs                       25
          mod.rs                              67
          promote.rs                          99
        collector/                           551  (2 fichiers)
          mod.rs                             240
          walk.rs                            311
      slot_class/                            177  (2 fichiers)
        mod.rs                                90
        mutation_visitor.rs                   87
      uninit_alloc/                          589  (3 fichiers)
        detect.rs                            245
        local_uses.rs                        198
        mod.rs                               146
    nullability/                             585  (4 fichiers)
      local_nullability.rs                   308
      mod.rs                                   7
      param_nullability.rs                   203
      safe_field_narrow.rs                    67
    numeric/                                2128  (10 fichiers)
      abs_idiom.rs                           317
      const_fold.rs                          391
      mod.rs                                  10
      peephole.rs                            363
      return_widening.rs                      83
      strength_reduce.rs                     375
      peephole/                              589  (4 fichiers)
        bool_literal.rs                       85
        narrow.rs                            286
        three_way.rs                         136
        vector.rs                             82
    redundancy/                              888  (5 fichiers)
      dce.rs                                 143
      mod.rs                                   5
      cse/                                   740  (3 fichiers)
        key.rs                               212
        mod.rs                               364
        writes.rs                            164
    transforms_schedule/                     553  (3 fichiers)
      mod.rs                                 225
      post_check.rs                          199
      pre_check.rs                           129
  pass/                                      339  (4 fichiers)
    facts.rs                                 119
    mod.rs                                    40
    report.rs                                 35
    watch.rs                                 145
  pretty/                                   1646  (7 fichiers)
    mod.rs                                   155
    hir_dump/                               1491  (6 fichiers)
      decisions.rs                           102
      expr.rs                                563
      loops.rs                               102
      mod.rs                                 304
      ops.rs                                  45
      stmt.rs                                375
  tests/                                    9031  (38 fichiers)  [test]
    array_literal_element_width.rs           325
    async_handle_move.rs                      88
    auto_vectorize_const_global_bound.rs      79
    enum_payload_coercion.rs                  74
    enumerated_calls.rs                      103
    error_cases.rs                           386
    escape_stamp.rs                           94
    extern_layout.rs                         157
    field_inline.rs                          353
    invariants.rs                            681
    local_nullability.rs                     402
    loop_hoist_displaced.rs                  434
    loop_hoist_purity.rs                     163
    mod.rs                                   188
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
    store_consume.rs                         327
    strict_errors.rs                         166
    super_call_self_attrs.rs                  87
    tail_release_order.rs                     73
    workspace.rs                             269
    core/                                   2323  (9 fichiers)
      control_flow.rs                        223
      declarations.rs                        441
      error_cases.rs                         286
      imports.rs                             249
      mod.rs                                  25
      operators.rs                           155
      scope.rs                               124
      simd.rs                                660
      types.rs                               160
```

### `axle_hir_facts` — the shared fact layer

The derivations several pass families read. Its membership rule is on its
[README](../../../crates/2-sema/axle_hir_facts/README.md).

```
src/
  lib.rs                                      66
  test_support.rs                             40  [test]
  call/                                      681  (5 fichiers)
    edge.rs                                   87
    from_hir.rs                              231
    mod.rs                                    19
    param_index.rs                           146
    resolve.rs                               198
  cfg/                                       594  (3 fichiers)
    descent.rs                               390
    mod.rs                                    15
    unwind.rs                                189
  int/                                       305  (4 fichiers)
    const_eval.rs                            126
    mod.rs                                    38
    transfers.rs                             106
    ty_range.rs                               35
  loops/                                     846  (5 fichiers)
    canon.rs                                 262
    counted.rs                               308
    cursor.rs                                247
    mod.rs                                    29
    tests.rs                                 289  [test]
  ownership/                                2619  (12 fichiers)
    escape.rs                                104
    mod.rs                                    42
    rc.rs                                    390
    reclaim.rs                               356
    retention.rs                             433
    strings.rs                               110
    param/                                  1123  (5 fichiers)
      keep.rs                                225
      mod.rs                                  22
      store_away.rs                          419
      capture/                               457  (2 fichiers)
        mod.rs                               192
        walk.rs                              265
    retention/                                61  (1 fichiers)
      testing.rs                              61
  place/                                     564  (7 fichiers)
    addr_taken.rs                             79
    alias.rs                                 130
    counts.rs                                 53
    index.rs                                 127
    mod.rs                                    41
    receiver.rs                               74
    root.rs                                   60
```
