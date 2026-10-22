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
  the rows of the pass tables plus the hand-placed steps, and no directory maps
  onto one table.
- **A table row is not a unit of work.** Rows range from 64 lines
  (`buf_count`) to 12 525 lines and 77 files (`relational`), and a row's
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
| `hir_analyses/` | 39 455 | 257 | Derive-and-stamp passes. Supplies the 63-row analyses table. |
| `hir_passes/` | 31 328 | 167 | HIR-rewriting passes. Supplies the two transform tables, six rows of the check table, one row of the analyses table, and hand-placed steps. |
| `hir_builder/` | 41 976 | 252 | AST → HIR lowering, id tables, stdlib synthesis, generic instantiation, **and** the pipeline orchestrator. |
| `hir_checks/` | 9 201 | 65 | Diagnostic-only walkers. Supplies 22 rows of the check table and 2 post-analyses steps. |
| `tests/` (in `src/`) | 9 807 | 41 | Crate-internal integration tests, incl. `invariants.rs`. |
| `error/` | 4 411 | 25 | `SemanticError`, `ErrorCode`, the `msg::*` factories (CONV-008). |
| `pretty/` | 1 649 | 7 | `pretty_type` (CONV-009) + the HIR dump. |
| `assignability/` | 611 | 2 | The assignability relation, shared by lowering and the checks. |
| `pass/` | 339 | 4 | The Axle half of the kernel's pass driver: the invalidation domain (`facts`), the schedule's diagnostic sink (`report`), the ran/changed observer (`watch`). Read by all three schedule tables, owned by none. |
| `tests/` (crate root) | 2 063 | 6 | `invariants.rs`, `samples.rs`, `generics.rs`, `node_id_uniqueness.rs`, `transform_independence.rs`, `support/`. |

The largest single files of `src/`, by **lines above the first inline
test module** — a hand-kept reading, not the gate's. The authority is
`axle_internal_lint`'s `file-too-long` (CONV-017), which measures production
lines as the file's length minus the exact span of every test-gated item, and
whose organic allowlist names the same population. The two agree to within a
few lines per file, and this table is the pocket view: a file here is a file to
watch, and a file that leaves this list is not. Every path is written from the
repository root, so `axle_doccheck` resolves it. Test code in its own right is
left out however long it is: a file under a `tests/` directory, a `tests.rs`, a
`*_tests.rs`.

| Lines | File |
|---:|---|
| 718 | `crates/2-sema/axle_sema/src/error/code.rs` |
| 590 | `crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs` |
| 574 | `crates/2-sema/axle_sema/src/pretty/hir_dump/expr.rs` |
| 561 | `crates/2-sema/axle_sema/src/hir_passes/memory/escape/arena/escape.rs` |
| 450 | `crates/2-sema/axle_sema/src/hir_passes/loops/licm/invariance.rs` |
| 447 | `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elem_ownership.rs` |
| 437 | `crates/2-sema/axle_sema/src/hir_passes/loops/auto_vectorize/emit.rs` |
| 401 | `crates/2-sema/axle_sema/src/hir_checks/exceptions/exception_check.rs` |

Four of these are allowlisted organic (`error/code.rs`, `hir_dump/expr.rs`,
`escape/arena/escape.rs`, `collections.rs`); the rest sit
under the cap, and the list exists to keep them there.

## The pipeline as executed

Seventeen stages, in the order `SemaPipeline::run_recovering` runs them. The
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
| 8 | `string_acquire::run` | 1 | hand | ✅ |
| 9 | `materialize_temps::run` | 1 | hand | ✅ |
| 10 | blocking checks + interleaved transforms | 28 | `Pipeline` (`checks_schedule`) | ✅ per row |
| 11 | `ffi_string_ownership::compute` | 1 | hand | ❌ |
| 12 | `ffi_string_ownership::compute_array_elems` | 1 | hand | ❌ |
| 13 | `async_lowering::run` (only when `inline_trivial` is on; off on the LSP path) | 1 | hand | ❌ |
| 14 | post-check transforms | 16 | `Pipeline` (`post_check::post_check_schedule`) | ✅ per row |
| 15 | analyses | 63 | `Pipeline` (`hir_analyses::schedule`) | ✅ per row |
| 16 | `assert_invariants` (debug builds only), then `value_trait_use` + `trait_field_gate` (only when `require_main` and not a stdlib module), then `trait_handle_dispatch` (always) | 4 | hand | ❌ |

Stages 11–13 and 16 do not appear in `axle build --verbose`. They hold seven
steps with no timing row: three in stages 11–13 and four in stage 16.

### Stage 10 — blocking checks (28 rows)

22 diagnostic-only checks (`main_present` among them, gated) and 6
HIR-rewriting transforms, interleaved:

```
ownership · ⟂own_arg_temps · ⟂param_rc_convention · ⟂local_nullability
⟂refcount_balance · ⟂drop_insertion · exception_check · flow · ctor_field_init · return_type
⟂return_widening · range_check · double_await · async_check · closeable_check
closure_capture · trait_edge_arity · trait_conformance · type_circuit · enum_payload
nullable_repr
extern_layout · catalogued_import · unsupported_features · aggregate_equality
print_args · allocation_count
main_present(gated)
```

`⟂` marks a rewriting transform. `drop_insertion` both rewrites and pushes
errors. `main_present` is the one gated row (`require_main && !is_stdlib_module`).

### Stage 15 — analyses (61 rows)

The table holds **63 rows**; the count in the heading above predates the last
two additions and is kept only so the heading's anchor stays put.

```
error_numbering · may_throw · tail_call · call_effects · purity · termination
cold_fn · arena_usage · nofree · ctor_init · zero_init · loop_shape
alloc_routing · loop_arena_scope · trip_count · loop_unroll · len_source
buf_count · field_len · index_signedness · scalar_signedness · div_guard
range · bounds_dom · bounds_redundancy · template_body · realloc_idiom
relational · accessor_shape · fault_lower · accessor_coalesce
narrowing_roundtrip · may_throw_post_fault · call_effects_post_fault · positive_range · float_divisor
loop_invariant_divisor · main_signature · tail_expr · param_abi_attrs
param_ref_attrs · load_abi_attrs · inline_decision · subclass_closure
trait_dispatch_rows · thread_locality · trait_box_synth · trait_impl_closure
rtti_layout · field_inline · field_layout · shared_weak_usage
loop_bounds_hoist · intrinsic_lowering · atomic_lowering · join_release
thread_result_release · address_taken · nonneg_params · short_trip
malloc_check_downgrade · assume_utility · access_bytes · monitor_exclusion
hash_key_usage
```

Four rows rewrite the HIR rather than only stamping it — `realloc_idiom` (whose
body lives in `hir_passes`), `fault_lower`, `accessor_coalesce`, and
`trait_box_synth` — and are built from `RewritePass` so they declare what they
destroy; all four answer `FactSet::NONE`, each for a reason written at its row.
The other fifty-nine are a `StampPass`, whose set is empty by construction and
has nothing to declare.

Twenty-one rows carry `optional(…)` and are skipped at `-O0`. Flipping an
`AnalysesRun` bit is *not* what decides that: seven bitless rows are mandatory
(`len_source`, `buf_count`, `scalar_signedness`, `trait_box_synth`,
`join_release`, `thread_result_release`, `access_bytes`), each for the reason
its row comment states.

`relational` is one row and a whole directory of files, with its own internal
sub-pass order held in code rather than in a table. It is the heaviest row of
the analyses phase.

### Where a diagnostic can come from

Four distinct places, which is why "does this program compile" is not answered by
`hir_checks` alone:

1. **During lowering** (`hir_builder`) — E0293/E0294 bounds stamps, E0030 trait
   contract, E0719/E0728 wrong consumption verb, E0707 raw pointer outside `unsafe`.
2. **The blocking-check table** — the 22 `hir_checks` rows.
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
freeing a frame address.

The domain grows one incident at a time, which is deliberate — the direction of
conservativity inverts here. Applying an invalidation *clears*, it does not
recompute, so over-declaring is not a wasted recomputation as it is in the
kernel: it is a false report on a correct pipeline. `axle_sema/src/pass/facts.rs` states
that at its `//!`. `const_fold` declares the fact too, on a verdict narrow
enough to be useful: `fold_program` answers `Changed::Yes` only when a fold made
an allocation's count or fill constant — a `None → Some` transition on
`as_int_literal`, read either side of the child walk. Any other fold arms
nothing, and declaring it would clear the bit on every compilation. The
post-check instance rarely freezes a count, so the hazard is mostly latent —
and reported the day it is not.

**Why `len_source` is mandatory.** Skipped, an access reaches codegen with no
usable length source and codegen emits *no bounds guard at all* — the opposite
of "a redundant header load where a constant was available".
`tests/samples/compile_pass/optimize/frontier/bounds_empty_array_index_zero_traps.axle`
reads slot 0 of a zero-length buffer and must trap; the floor differential holds it.

**Cross-phase edges** remain unexpressed: the four tables are still four
`Pipeline`s, so `alloc_routing` after the `uninit_alloc` transform, `trip_count`
after `auto_vectorize` and `realloc_idiom` after `drop_insertion` are prose in a
row comment rather than `provides` edges. Their *order* is nonetheless checked as
one sequence — `hir_builder::pipeline::whole_order` concatenates the four tables'
`OrderSpec`s once per process, which is the scope at which the two tier rules
mean anything.

The tier is claimed only by the twenty transforms (`Transform::tier`), where two
differential guards hold it to its word. Of the 63 analyses rows, the 42 mandatory
ones declare `Lower`; the 21 wrapped in `optional(…)` declare `Optimise` and are
held to that claim by the same two guards.

## Observability

Two tiers, per [`analyses/decision-journal.md`](analyses/decision-journal.md):

- **`Profiler`** (`axle build --verbose`) — one row per scheduled pass plus the
  hand-placed steps that carry a `timed(...)` call. Seven steps carry none
  (stages 11–13, 16).
- **`pass::watch::observer`** — a decision-field fingerprint before and after
  every row of every table, reported into the decision journal as
  "ran / changed nothing / gated out". It sees only scheduled rows, so the
  hand-placed steps are outside it.

`AnalysesRun` carries 40 bits, 38 of which `HirProgram::assert_analyses_ran`
requires in debug builds. The two it does not — `accessor_shape` and
`class_invariants` — are the `optional` group of that declaration. Neither
bit's absence from the assertion is a tier heuristic: `accessor_shape` has an
optional row, while `class_invariants` has no schedule row at all. Four are
set by hand inside a pass body rather than through a schedule row's `flips =`
hook: `ffi_string_ownership`, `returns_owned_string`
(both outside any schedule), `accessor_shape`, `class_invariants`.

`drop_plan` is not a "did it run" marker like the rest: it is the one
fact a rewrite can *clear*. It reads false at the end of sema exactly when a row
that declared `SemaFact::DropPlan` ran after `drop_insertion` drew the plan, and
the assertion says so rather than leaving the program to free a frame address.

## What the level controls

`-O` governs three pipelines, as a monotone chain over all of them:

| level | HIR transforms | LLVM IR passes | codegen scheduler |
|---|---|---|---|
| `-O0` | only the `PassTier::Lower` ones | none | LLVM `None` |
| `-O1` *(default)* | all twenty | the canonicalisation spec + the cost-model `inline` | `Less` |
| `-O2` / `-O3` | all twenty | `-O2` / `-O3` | `Default` / `Aggressive` |

`OptLevel` is defined in `crates/3-codegen/axle_codegen/src/config.rs`; the
questions it answers are asked apart so a call site says which it means:
`OptLevel::runs_ir_pipeline()` is "any LLVM IR pass runs" (`-O ≥ 1`),
`OptLevel::runs_optimiser()` is "the LLVM optimiser runs" (`-O ≥ 2`), and
`OptLevel::runs_cost_model_inliner()` is "LLVM's inliner runs" (`-O ≥ 1`).
`-O1` answers yes to the first and the third and no to the second; `-O0` to none.
The pass
strings live in [`../codegen/optimization/overview.md`](../codegen/optimization/overview.md).

`OptLevel::enables_hir_transforms()` is the floor switch, threaded through
`AnalyzeOptions::run_optional_passes` → `LowerCtx` → `PipelineConfig`. It is
what lets "is an optimisation responsible for this" be asked of the HIR
rewrites, not only of LLVM.

`AnalyzeOptions::disabled_transforms` remains, for attribution rather than for a
level: it names *individual* passes to drop. Its callers are the `axle_mcp`
`axle_matrix` tool and the diagnostics differential.

The analyses honour the floor too: 21 of the 61 rows carry `optional(…)` and are
skipped at `-O0`, each because its own comment states the conservative default
its absent stamp leaves behind. The rows it skips are the heavy ones, so the
floor's run is shorter — which matters less for speed than for
what the instrument can answer: a floor that still ran the bounds-elision
analyses could not bisect a bug one of them caused.

The 42 that stay mandatory include the seven whose "no `AnalysesRun` bit" reads
like optionality and is not — among them `buf_count`, which prunes a stale count
whose survival *un-guards* an overrun, `trait_box_synth`, which materialises the
dispatch rows a primitive coerced to a trait needs, `thread_result_release`,
whose absence leaks every owned `Thread` result, and `len_source` (above).

The floor is held by two differential guards, both over the real corpus:

| Guard | Compares |
|---|---|
| `axle_sema/tests/transform_independence.rs` | diagnostics as `(code, span)` pairs, full set vs floor |
| `axle_cli`'s `opt_floor_equivalence` | exit code + stdout of every runnable sample, `-O0` vs `-O1` |

The second is what holds the escape fact apart from its rewrite: an owned class
local left on the heap at `-O0` must still get its destructor, so
`escape_analyse` stamps `AllocEscape` on every allocation and `drop_insertion`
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
  lib.rs                                      78
  assignability/                             721  (2 fichiers)
    mod.rs                                   338
    rules.rs                                 383
  error/                                    4488  (25 fichiers)
    code.rs                                  719
    diag.rs                                  162
    mod.rs                                    22
    msg/                                    3585  (22 fichiers)
      access.rs                              253
      annotation.rs                          229
      arith.rs                               132
      async_rules.rs                         194
      bounds.rs                               49
      concurrency.rs                         139
      exception.rs                           128
      flow.rs                                385
      globals.rs                              19
      internal.rs                            221
      layout.rs                              159
      memory.rs                               76
      mod.rs                                  27
      name.rs                                217
      oop.rs                                 335
      ownership.rs                           106
      pattern.rs                              75
      simd.rs                                157
      target.rs                               64
      tuple.rs                                46
      types.rs                               429
      unsupported.rs                         145
  hir_analyses/                            41343  (270 fichiers)
    mod.rs                                   132
    schedule.rs                              392
    schedule_bounds.rs                       108
    schedule_row.rs                           94
    abi/                                    1132  (6 fichiers)
      load_abi_attrs.rs                      228
      main_signature.rs                       19
      mod.rs                                   9
      param_abi_attrs.rs                     374
      param_ref_attrs.rs                      87
      param_ref_walk.rs                      415
    arithmetic/                             3044  (22 fichiers)
      div_guard.rs                           111
      loop_invariant_divisor.rs              239
      mod.rs                                  17
      nonneg_params.rs                       333
      positive_range.rs                      110
      scalar_signedness.rs                   111
      assume_utility/                        751  (5 fichiers)
        filter.rs                            130
        mod.rs                                78
        tested.rs                            199
        tests.rs                             441  [test]
        verdict.rs                           344
      float_divisor/                        1113  (8 fichiers)
        condition.rs                         169
        flow.rs                              311
        known.rs                             116
        mod.rs                                67
        proof.rs                             177
        tests.rs                             509  [test]
        writes.rs                            110
        flow/                                163  (1 fichiers)
          dispatch.rs                        163
      index_signedness/                      259  (3 fichiers)
        mod.rs                                66
        nonneg.rs                            104
        stamp.rs                              89
    bounds/                                17885  (112 fichiers)
      bounds_dom.rs                          315
      mod.rs                                  19
      narrowing_roundtrip.rs                  60
      accessor_coalesce/                     415  (3 fichiers)
        mod.rs                                45
        rewrite.rs                           234
        shape.rs                             136
      bounds_dom/                            351  (1 fichiers)
        sig.rs                               351
      bounds_redundancy/                     932  (5 fichiers)
        access.rs                            111
        mod.rs                               336
        scan.rs                              368
        spine.rs                             117
        scan/                                  0  (1 fichiers)
          tests.rs                           175  [test]
      range/                                3205  (22 fichiers)
        callees.rs                            90
        carry.rs                             178
        collect.rs                           195
        ctx.rs                               214
        env.rs                               123
        eval.rs                              421
        eval_pure.rs                          69
        interp.rs                            353
        jumps.rs                             109
        loop_guard.rs                         94
        mod.rs                               179
        narrow.rs                            144
        place.rs                             111
        remainder.rs                          80
        try_catch.rs                          70
        sealed_tables/                       775  (7 fichiers)
          declared.rs                        232
          inductive.rs                        71
          mod.rs                              32
          ranges.rs                           63
          tests.rs                           787  [test]
          unbound.rs                          23
          uses.rs                            354
      relational/                          12588  (78 fichiers)
        methods.rs                            69
        mod.rs                                96
        run.rs                               260
        test_support.rs                      228  [test]
        trace.rs                             242  [test]
        container/                          1541  (8 fichiers)
          bare_term.rs                        26
          field_write.rs                     108
          grow.rs                            313
          grow_precondition.rs               351
          mod.rs                              23
          positivity.rs                      269
          positivity_discharge.rs            256
          positivity_local.rs                195
        dataflow/                           1343  (7 fichiers)
          flow.rs                            409
          merge.rs                            65
          mod.rs                              16
          nonneg.rs                          236
          read_solved.rs                     286
          units.rs                           210
          width_stamp.rs                     121
        domain/                              790  (6 fichiers)
          decompose.rs                        25
          mod.rs                              12
          terms.rs                           237
          ty_facts.rs                         53
          decompose/                         463  (2 fichiers)
            conditions.rs                    107
            operands.rs                      356
        fault/                              1877  (16 fichiers)
          fault_summary.rs                   145
          mod.rs                              12
          fault_lower/                      1308  (10 fichiers)
            guard.rs                         145
            kill.rs                          262
            lower.rs                         253
            mod.rs                            57
            recognise.rs                     267
            route.rs                         208
            run.rs                            45
            splice.rs                         71
            test_support.rs                   23  [test]
            write.rs                         497  [test]
          interproc_fault/                   412  (4 fichiers)
            call_site.rs                     158
            entry.rs                         159
            mod.rs                            43
            receiver.rs                       52
        graph/                              2736  (14 fichiers)
          cfg.rs                             445
          cfg_types.rs                       267
          extract.rs                         410
          field_barrier.rs                   305
          mod.rs                              16
          record.rs                          177
          seed.rs                            131
          cfg/                               985  (7 fichiers)
            access_fact.rs                    55
            expr.rs                          267
            queries.rs                       133
            shape.rs                         113
            stmt.rs                          417
            tests.rs                         540  [test]
            wire.rs                          121  [test]
        interproc/                          2529  (12 fichiers)
          accessor_stamp.rs                  102
          interface.rs                       145
          mod.rs                              18
          sealed_callees.rs                  278
          size_ctx.rs                        352
          whole_program.rs                    46
          size_effect/                       634  (2 fichiers)
            derive.rs                        363
            mod.rs                           271
          whole_program/                     954  (4 fichiers)
            fixpoint.rs                      436
            keys.rs                          131
            propose.rs                       249
            sites.rs                         138
        invariant/                          1347  (10 fichiers)
          class_invariant.rs                  74
          consume.rs                         155
          external_write.rs                  110
          field_mutation.rs                   98
          invariant.rs                       432
          invariant_solve.rs                 175
          literal_writes.rs                  194
          mod.rs                              32
          place_inv.rs                        28
          static_lengths.rs                   49
    dispatch/                                752  (9 fichiers)
      atomic_lowering.rs                      32
      inline_decision.rs                     236
      intrinsic_lowering.rs                   34
      mod.rs                                  16
      subclass_closure.rs                    151
      template_body.rs                        79
      trait_box_synth.rs                      38
      trait_dispatch_rows.rs                 115
      trait_impl_closure.rs                   51
    effects/                                2507  (16 fichiers)
      arena_usage.rs                          48
      call_effects.rs                        357
      cold_fn.rs                             220
      error_numbering.rs                      33
      may_throw.rs                           272
      mod.rs                                  18
      nofree.rs                              276
      purity.rs                              346
      tail_call.rs                           126
      tail_expr.rs                            69
      termination/                           742  (6 fichiers)
        call_edges.rs                         61
        counted_for.rs                       192
        loop_class.rs                         80
        mod.rs                               183
        tests.rs                             524  [test]
        walker.rs                            226
    layout/                                 1787  (10 fichiers)
      access_align.rs                        273
      access_bytes.rs                        222
      hash_key_usage.rs                       92
      mod.rs                                  14
      rtti_layout.rs                         243
      field_inline/                          638  (3 fichiers)
        gate.rs                              206
        mod.rs                               122
        scan.rs                              310
      field_layout/                          305  (2 fichiers)
        mod.rs                               176
        rank.rs                              129
    length/                                 1106  (12 fichiers)
      buf_count.rs                            64
      len_source.rs                          271
      mod.rs                                  11
      buf_count/                               0  (1 fichiers)
        tests.rs                             170  [test]
      field_len/                             760  (7 fichiers)
        candidates.rs                        107
        constructors.rs                      187
        count.rs                              82
        mod.rs                                69
        scan.rs                              221
        stamp.rs                              94
        tests.rs                             577  [test]
      len_source/                              0  (1 fichiers)
        tests.rs                             255  [test]
    loops/                                  4295  (32 fichiers)
      loop_shape.rs                          104
      mod.rs                                  18
      short_trip.rs                          222
      trip_count.rs                          139
      unpredictable_branch.rs                 72
      loop_bounds_hoist/                    2754  (15 fichiers)
        base.rs                              190
        bound_invariance.rs                   80
        callee_stores.rs                     135
        exactness.rs                          72
        groups.rs                            358
        keys.rs                              171
        mod.rs                               245
        nest.rs                              418
        scan.rs                              253
        sites.rs                             243
        stable_callees.rs                    189
        unconditional.rs                     220
        verdict.rs                            87
        writes.rs                             93
        exactness/                             0  (1 fichiers)
          tests.rs                           167  [test]
      loop_unroll/                           986  (11 fichiers)
        annotator.rs                          84
        boost_cost.rs                         56
        decide.rs                            110
        mod.rs                                42
        nested.rs                             78
        random_access.rs                     286
        small_unroll.rs                       24
        strided.rs                           153
        vector_main.rs                        50
        verdict.rs                           103
        decide/                                0  (1 fichiers)
          tests.rs                           320  [test]
      short_trip/                              0  (1 fichiers)
        tests.rs                             421  [test]
    memory/                                 5525  (32 fichiers)
      address_taken.rs                       201
      ctor_init.rs                           200
      join_release.rs                         55
      launch_result.rs                        44
      malloc_check_downgrade.rs               90
      mod.rs                                  24
      monitor_exclusion.rs                   128
      returns_owned_string.rs                262
      shared_weak_usage.rs                    91
      string_accumulator.rs                  234
      thread_result_release.rs               119
      zero_init.rs                           100
      alloc_routing/                         670  (3 fichiers)
        mod.rs                               232
        strategy.rs                          438
        tests.rs                             449  [test]
      ffi_string_ownership/                 1256  (5 fichiers)
        disqualify.rs                        295
        facts.rs                             263
        mod.rs                               179
        array_elems/                         519  (2 fichiers)
          disqualify.rs                      314
          mod.rs                             205
      launch_result/                         629  (4 fichiers)
        awaited.rs                           268
        proofs.rs                            303
        release.rs                            58
        tests.rs                             159  [test]
      loop_arena_scope/                      686  (5 fichiers)
        annotate.rs                          138
        checker.rs                           222
        mod.rs                                91
        origin.rs                            235
        tests.rs                             685  [test]
      thread_locality/                       736  (3 fichiers)
        mod.rs                               219
        seed.rs                              256
        stamp.rs                             261
    shared/                                 2584  (15 fichiers)
      call_graph.rs                           70
      div_facts.rs                           166
      enumerated_calls.rs                    251
      inline_expansion.rs                    142
      mod.rs                                  19
      mul_induction.rs                       259
      nonneg_facts.rs                        190
      purity_compose.rs                      115
      return_summary.rs                      242
      handle_flow/                          1130  (6 fichiers)
        flow.rs                              250
        handles.rs                            95
        mod.rs                               131
        summary.rs                            54
        walk.rs                              442
        walk/                                158  (1 fichiers)
          control.rs                         158
  hir_builder/                             44346  (262 fichiers)
    api.rs                                   416
    declaration_visitor.rs                   117
    mod.rs                                    59
    module_key.rs                             46
    rebound.rs                               125
    scope.rs                                 189
    annotation/                              648  (7 fichiers)
      binding.rs                              40
      members.rs                              83
      mod.rs                                  64
      report.rs                              113
      resolve.rs                              81
      site.rs                                 93
      vocabulary.rs                          174
    bounds/                                  723  (4 fichiers)
      infer.rs                                87
      mod.rs                                 206
      propagate.rs                           166
      scope.rs                               264
    ctx/                                    1714  (12 fichiers)
      callable.rs                            111
      crate_ctx.rs                            91
      diagnostics.rs                         111
      function_ctx.rs                        148
      generics.rs                            192
      lower_ctx.rs                           353
      mod.rs                                  27
      options.rs                             135
      scope_doors.rs                         119
      snapshot.rs                            166
      synthesis_guards.rs                    119
      type_declarations.rs                   142
    expr/                                  17073  (104 fichiers)
      layout_query.rs                        154
      mod.rs                                 328
      tests.rs                               324  [test]
      thin_fn.rs                             176
      access_grp/                            889  (5 fichiers)
        access.rs                            369
        builtin_property_lowering.rs          86
        lvalue.rs                            304
        mod.rs                                13
        pointer_ops.rs                       117
      assignment/                            865  (5 fichiers)
        classify.rs                           47
        compound.rs                          309
        mod.rs                               220
        narrowing.rs                          93
        rmw.rs                               196
      binary/                               1052  (9 fichiers)
        arith.rs                             214
        bit.rs                                95
        bit_vector.rs                        120
        cmp.rs                               196
        dispatch.rs                          139
        logic.rs                              42
        mod.rs                                73
        range.rs                              81
        shift_count.rs                        92
      coerce/                               1260  (8 fichiers)
        cast_classify.rs                     175
        const_int.rs                          86
        fn_ptr_cast.rs                        63
        into_slot.rs                         264
        mod.rs                                19
        string_concat.rs                     232
        type_ops.rs                          266
        unary.rs                             155
      ctrl/                                 2052  (9 fichiers)
        catch_expr.rs                        241
        lambda.rs                            331
        lambda_capture.rs                    186
        match_type.rs                        141
        mod.rs                                93
        match_expr/                         1060  (4 fichiers)
          exhaustive.rs                      255
          mod.rs                             262
          pattern_lower.rs                   385
          pattern_variant.rs                 158
      dispatch/                             7174  (49 fichiers)
        calls_tests.rs                       678
        concurrency.rs                       156
        mod.rs                                10
        calls/                              6330  (46 fichiers)
          method.rs                          324
          mod.rs                              48
          thread_call.rs                      87
          args/                              915  (6 fichiers)
            arg_slots.rs                     154
            mod.rs                            23
            named_args.rs                    146
            resolution.rs                    175
            return_ty.rs                     147
            signature.rs                     270
          intrinsics/                       2630  (22 fichiers)
            async_call.rs                    102
            checked_narrow.rs                139
            mod.rs                            25
            primitives.rs                    130
            shared_call.rs                   156
            task_methods.rs                   90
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
          method/                            715  (6 fichiers)
            finish.rs                        163
            safe_method.rs                    50
            safe_nav.rs                      149
            shared_receiver.rs                85
            static_call.rs                   233
            struct_receiver.rs                35
          path/                              656  (4 fichiers)
            enum_ctor.rs                     141
            free_function.rs                 318
            mod.rs                            12
            scoped_call.rs                   185
          traits/                            955  (5 fichiers)
            mod.rs                            13
            trait_dispatch.rs                193
            trait_fallback.rs                128
            trait_box/                       621  (2 fichiers)
              mod.rs                         296
              synth.rs                       325
      leaves/                                725  (5 fichiers)
        identifier.rs                        204
        literals.rs                          159
        mod.rs                                 8
        scoped_path.rs                       297
        self_expr.rs                          57
      mem/                                  2398  (10 fichiers)
        allocation.rs                        296
        allocation_tests.rs                  113
        array_buf_binding.rs                 188
        array_concat.rs                      338
        array_repeat.rs                      274
        collections.rs                       332
        ctor_check.rs                        330
        mod.rs                                17
        shared_array.rs                      107
        struct_literal.rs                    403
    function/                               1435  (10 fichiers)
      builder.rs                             361
      declared.rs                             64
      field_defaults.rs                      146
      implicit_super.rs                       71
      lower_param.rs                          61
      mod.rs                                 289
      receiver.rs                            178
      throws.rs                               21
      trait_methods.rs                       195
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
    passes/                                 2937  (17 fichiers)
      annotation_check.rs                     73
      class_statics.rs                        57
      declared_bindings.rs                    86
      field_layouts.rs                       130
      global_const_eval.rs                   235
      inheritance_check.rs                   175
      link_libs.rs                            27
      lower_decls.rs                         430
      method_tables.rs                        49
      mod.rs                                 220
      native_symbol_collision.rs              77
      preregister_ids.rs                     437
      preregister_signatures.rs              344
      register_refusals.rs                   115
      target_filter.rs                       279
      use_tree.rs                            129
      xcrate.rs                               74
    pipeline/                               1181  (6 fichiers)
      checks_schedule.rs                     265
      front.rs                               336
      mod.rs                                  14
      orchestrate.rs                         429
      support.rs                              48
      whole_order.rs                          89
    stdlib_class/                           7555  (37 fichiers)
      abstract_instances.rs                   85
      body_remap.rs                          161
      ctor_shape.rs                          118
      definition.rs                          103
      free_function.rs                       221
      generic_template.rs                    351
      handle_verdict.rs                      156
      mod.rs                                 175
      native_fn.rs                           173
      register.rs                            346
      register_methods.rs                    110
      synthesize.rs                          358
      synthesize_const.rs                     72
      synthesize_struct.rs                   141
      synthesize_trait.rs                    211
      type_ref.rs                            198
      instantiate/                          4576  (21 fichiers)
        args.rs                              156
        body_subst.rs                        108
        bounds.rs                            305
        build.rs                             375
        element_ownership.rs                 369
        element_reclaim.rs                   432
        free_fn.rs                           202
        match_type_fold.rs                   135
        method_clone.rs                      330
        mint.rs                              163
        mod.rs                               318
        queries.rs                            82
        rebinding.rs                         174
        respecialise.rs                       64
        slot_ownership.rs                    128
        subst.rs                             213
        table_rebuild.rs                      84
        when_materialise.rs                  118
        fuse_entries/                        820  (3 fichiers)
          mod.rs                             255
          rewrite.rs                         389
          verify.rs                          176
    stmt/                                   2735  (17 fichiers)
      block.rs                               114
      defer.rs                                15
      destructure.rs                         182
      exceptions.rs                          275
      free.rs                                 25
      if_stmt.rs                              66
      loops.rs                               367
      mod.rs                                 227
      release_slot.rs                        135
      return_stmt.rs                          46
      super_call.rs                          173
      synchronized.rs                         94
      var_decl.rs                            299
      loops/                                 717  (4 fichiers)
        for_of_array.rs                      202
        for_of_iteration.rs                  278
        for_of_protocol.rs                   151
        synthetic.rs                          86
    synth_dtor/                             1259  (5 fichiers)
      field_cleanup.rs                       274
      mod.rs                                 310
      owned_string_fields.rs                 315
      plan.rs                                206
      stamp.rs                               154
    synthesis/                               508  (2 fichiers)
      mod.rs                                 263
      referenced_types.rs                    245
    tables/                                  796  (4 fichiers)
      exports.rs                             167
      mod.rs                                  29
      names.rs                               335
      signatures.rs                          265
    type_def/                               3350  (17 fichiers)
      alias.rs                                20
      class.rs                               275
      class_inherit.rs                       218
      class_methods.rs                       285
      enum_.rs                               258
      field_default.rs                       179
      layout.rs                               74
      layout_decl.rs                          69
      mod.rs                                 139
      struct_.rs                             132
      supertypes.rs                           77
      trait_def.rs                           314
      trait_default.rs                       442
      trait_default_carry.rs                 306
      trait_default_value.rs                 256
      trait_source.rs                        152
      when_methods.rs                        154
    types/                                   678  (5 fichiers)
      mod.rs                                 245
      named_refs.rs                           67
      names.rs                                58
      resolve_ctx.rs                         308
      tests.rs                               303  [test]
    util/                                      3  (1 fichiers)
      mod.rs                                   3
    visibility/                              182  (1 fichiers)
      mod.rs                                 182
  hir_checks/                               9424  (68 fichiers)
    allocation_count.rs                      109
    harness.rs                                28
    main_present.rs                           64
    mod.rs                                    48
    unsupported_features.rs                  139
    zero_init_owner.rs                        90
    concurrency/                            1417  (11 fichiers)
      async_check.rs                         114
      closure_capture.rs                     212
      double_await.rs                         27
      mod.rs                                  13
      type_reach.rs                          108
      async_check/                           943  (5 fichiers)
        async_callee_name.rs                  53
        async_cleanup.rs                      92
        async_rules.rs                       421
        lent_launch.rs                       377
        tests.rs                            1025  [test]
      double_await/                            0  (1 fichiers)
        tests.rs                             769  [test]
    ctor_field_init/                         671  (5 fichiers)
      fields.rs                               73
      mod.rs                                  48
      no_constructor.rs                       53
      rules.rs                                88
      walk.rs                                409
    exceptions/                              973  (5 fichiers)
      exception_check.rs                     408
      handle_origins.rs                      369
      mod.rs                                  12
      type_circuit.rs                        105
      exception_check/                        79  (1 fichiers)
        throwable_operands.rs                 79
    ffi/                                     397  (3 fichiers)
      catalogued_import.rs                   149
      extern_layout.rs                       239
      mod.rs                                   9
    flow/                                   1104  (10 fichiers)
      bare_return.rs                          32
      bool_condition.rs                       95
      break_continue.rs                      124
      mod.rs                                  45
      range_check.rs                          80
      reachable_return.rs                     34
      return_type.rs                          98
      definite_assignment/                   596  (3 fichiers)
        assign_target.rs                      37
        collect.rs                           144
        mod.rs                               415
    ownership/                              2979  (16 fichiers)
      borrow_escape.rs                       349
      closeable_check.rs                     283
      mod.rs                                  40
      mutate.rs                               55
      projection.rs                           54
      receiver_move.rs                       167
      receiver_mut.rs                        150
      flow/                                 1881  (9 fichiers)
        diagnostics.rs                       430
        field_chain.rs                        96
        mod.rs                               100
        state.rs                             355
        tracker.rs                           122
        walk/                                778  (4 fichiers)
          branches.rs                        131
          expr.rs                            307
          mod.rs                              95
          stmt.rs                            245
    traits/                                  980  (7 fichiers)
      edge_arity.rs                          129
      mod.rs                                  16
      trait_binding.rs                       100
      trait_conformance.rs                   385
      trait_field_gate.rs                     95
      trait_handle_dispatch.rs               148
      value_trait_use.rs                     107
    types/                                   425  (5 fichiers)
      aggregate_equality.rs                  163
      enum_payload.rs                         45
      mod.rs                                  12
      nullable_repr.rs                       142
      print_args.rs                           63
  hir_passes/                              33621  (191 fichiers)
    mod.rs                                    52
    pipeline.rs                              273
    temp_local.rs                            114
    transform.rs                             228
    branch_outline/                          729  (5 fichiers)
      extract.rs                             248
      mod.rs                                  32
      pass.rs                                 59
      region.rs                              390
      tests.rs                               344  [test]
    concurrency/                            2209  (10 fichiers)
      mod.rs                                   4
      async_lowering/                       2205  (9 fichiers)
        extract.rs                           100
        frame.rs                             194
        frame_release.rs                     266
        mod.rs                               308
        normalize.rs                         278
        release_nulling.rs                   346
        rewrite.rs                           232
        segments/                            481  (2 fichiers)
          dispatch.rs                         94
          mod.rs                             387
    dispatch/                               1188  (7 fichiers)
      mod.rs                                   7
      prim_bound_dispatch.rs                  79
      ctor_inline/                           429  (2 fichiers)
        mod.rs                               353
        substitute.rs                         76
      factory_inline/                        264  (1 fichiers)
        mod.rs                               264
      inline_trivial/                        409  (2 fichiers)
        mod.rs                               356
        substitute.rs                         53
    idioms/                                 3691  (19 fichiers)
      mod.rs                                   7
      array_idioms/                         1521  (7 fichiers)
        alias.rs                             247
        array_move.rs                        169
        calloc_elision.rs                    193
        fission.rs                           150
        for_loop.rs                          122
        mod.rs                               267
        recognise.rs                         373
      realloc_idiom/                         793  (4 fichiers)
        mod.rs                               214
        places.rs                            294
        recognise.rs                         285
        tests.rs                             967  [test]
      upsert_idiom/                         1370  (7 fichiers)
        inert.rs                             155
        mod.rs                               318
        recognise.rs                         215
        roles.rs                             195
        shape.rs                             163
        slot_preserving.rs                   324
        tests.rs                            1021  [test]
    loops/                                  4581  (24 fichiers)
      mod.rs                                   9
      auto_vectorize/                       1788  (8 fichiers)
        bounds.rs                            176
        emit.rs                              437
        legality.rs                           97
        mod.rs                               404
        node.rs                              104
        reduce.rs                            420
        refusal.rs                            70
        walk.rs                               80
      gather_prefetch/                       730  (4 fichiers)
        declared.rs                           68
        mod.rs                               323
        recognise.rs                         339
        tests.rs                            1022  [test]
      licm/                                  836  (3 fichiers)
        invariance.rs                        450
        load_hoist.rs                         48
        mod.rs                               338
      monotonic_break/                       456  (3 fichiers)
        mod.rs                               168
        pattern.rs                           224
        rewrite.rs                            64
      self_tail_call/                        762  (5 fichiers)
        eligibility.rs                        95
        journal.rs                            66
        mod.rs                                68
        rewrite.rs                           303
        transform.rs                         230
    memory/                                15988  (95 fichiers)
      exception_message.rs                   323
      materialize_temps.rs                   332
      mod.rs                                  21
      own_arg_temps.rs                       396
      param_rc_convention.rs                 164
      ptr_offset.rs                          245
      refcount_balance.rs                    415
      drop_insertion/                       9553  (55 fichiers)
        acquisition.rs                       226
        awaited_tests.rs                     190  [test]
        block_tail.rs                        277  [test]
        borrow_alias.rs                       76
        classify.rs                          132
        closure_env.rs                       146
        collectors.rs                        280
        driver.rs                            118
        elem_ownership.rs                    447
        emit_dec.rs                          216
        exit_retention.rs                    155
        exit_scene.rs                        273  [test]
        explicit_free.rs                     152  [test]
        field_plan.rs                        309
        field_store.rs                       322
        first_store.rs                       143
        for_function.rs                      167
        fresh_arrays.rs                       57
        future_handle.rs                     334
        handle_decl.rs                       351
        handle_return.rs                     114
        handle_stmt.rs                       255
        handle_store.rs                      202
        join_ownership.rs                     40
        local_cfg.rs                         385
        local_flow.rs                        246
        local_reclaim.rs                     396
        mod.rs                               132
        moved_out.rs                         368
        net_zero_alias.rs                     93
        own_params.rs                        279
        owned_object.rs                       43
        parked_locals.rs                     196
        program_facts.rs                     165
        program_tables.rs                     73
        realias.rs                           251
        reclaimable_ty.rs                     75
        release.rs                           390
        release_audit.rs                      73
        release_order.rs                     189
        returns_fresh.rs                     376
        scope.rs                              87
        shared_reclaim.rs                     74
        sole_use_temps.rs                    128
        string_reclaim.rs                    180
        terminates.rs                         28
        test_support.rs                      159  [test]
        tests.rs                            1563  [test]
        transferred.rs                        89  [test]
        unwind_reach.rs                      154
        unwind_stamp.rs                       46
        unwind_withheld.rs                    53
        walker.rs                            450
        walker_ops.rs                        423
        withheld.rs                          110
      escape/                               3265  (21 fichiers)
        frame_confinement.rs                 111
        mod.rs                               177
        origin.rs                            143
        owned_stack.rs                       214
        owned_util.rs                        109
        promoter.rs                          162
        seal.rs                              163
        stamp.rs                              63
        tests.rs                            1395  [test]
        arena/                               758  (4 fichiers)
          escape.rs                          561
          frame_util.rs                       25
          mod.rs                              65
          promote.rs                         107
        collector/                           562  (2 fichiers)
          mod.rs                             258
          walk.rs                            304
        handover/                            803  (6 fichiers)
          entry.rs                           131
          fate.rs                            233
          last_use.rs                        306
          mod.rs                              32
          stamp.rs                           101
          tests.rs                           429  [test]
      slot_class/                            177  (2 fichiers)
        mod.rs                                90
        mutation_visitor.rs                   87
      string_acquire/                        508  (7 fichiers)
        container.rs                          37
        driver.rs                             45
        exception.rs                         149
        mod.rs                                40
        rewriter.rs                          237
        tests.rs                             252  [test]
        views.rs                              75  [test]
      uninit_alloc/                          589  (3 fichiers)
        detect.rs                            245
        local_uses.rs                        198
        mod.rs                               146
    nullability/                             595  (4 fichiers)
      local_nullability.rs                   308
      mod.rs                                   7
      param_nullability.rs                   213
      safe_field_narrow.rs                    67
    numeric/                                2519  (15 fichiers)
      abs_idiom.rs                           317
      const_fold.rs                          395
      mod.rs                                  11
      peephole.rs                            363
      return_widening.rs                      83
      strength_reduce.rs                     375
      mersenne_modulo/                       386  (5 fichiers)
        dividend.rs                           60
        divisor.rs                            98
        fold.rs                              121
        mod.rs                               107
        tests.rs                             347  [test]
      peephole/                              589  (4 fichiers)
        bool_literal.rs                       85
        narrow.rs                            286
        three_way.rs                         136
        vector.rs                             82
    redundancy/                              915  (5 fichiers)
      dce.rs                                 170
      mod.rs                                   5
      cse/                                   740  (3 fichiers)
        key.rs                               212
        mod.rs                               364
        writes.rs                            164
    transforms_schedule/                     539  (3 fichiers)
      mod.rs                                 188
      post_check.rs                          218
      pre_check.rs                           133
  pass/                                      339  (4 fichiers)
    facts.rs                                 119
    mod.rs                                    40
    report.rs                                 35
    watch.rs                                 145
  pretty/                                   1668  (8 fichiers)
    mod.rs                                   159
    hir_dump/                               1509  (7 fichiers)
      decisions.rs                           102
      expr.rs                                350
      forms.rs                               237
      loops.rs                               102
      mod.rs                                 305
      ops.rs                                  45
      stmt.rs                                368
  tests/                                   12181  (47 fichiers)  [test]
    accessor_coalesce.rs                     240
    array_literal_element_width.rs           325
    async_handle_move.rs                      88
    auto_vectorize_const_global_bound.rs      79
    compound_float_division.rs                90
    enum_payload_coercion.rs                  74
    enumerated_calls.rs                      103
    error_cases.rs                           386
    escape_stamp.rs                           94
    extern_layout.rs                         157
    field_inline.rs                          353
    for_of_iteration.rs                      407
    generic_application.rs                   539
    invariants.rs                            681
    local_nullability.rs                     402
    loop_hoist_displaced.rs                  434
    loop_hoist_purity.rs                     379
    method_return_summary.rs                 377
    mod.rs                                   209
    param_alias_release.rs                   297
    pipeline_gating.rs                        64
    relational_class_invariant_stamp.rs      313
    relational_consume.rs                    223
    relational_interproc.rs                  232
    relational_invariant.rs                  568
    relational_unsat_state.rs                 94
    relational_whole_program.rs              276
    relational_write_shape.rs                310
    same_frame_try_release.rs                 76
    sealed_callees.rs                        111
    short_trip_loops.rs                      110
    stdlib_factory_release.rs                 55
    store_consume.rs                         327
    strict_errors.rs                         167
    super_call_self_attrs.rs                  87
    tail_release_order.rs                     73
    workspace.rs                             671
    workspace_traits.rs                      348
    core/                                   2362  (9 fichiers)
      control_flow.rs                        225
      declarations.rs                        475
      error_cases.rs                         287
      imports.rs                             249
      mod.rs                                  25
      operators.rs                           156
      scope.rs                               125
      simd.rs                                660
      types.rs                               160
```

### `axle_hir_facts` — the shared fact layer

The derivations several pass families read. Its membership rule is on its
[README](../../../crates/2-sema/axle_hir_facts/README.md).

```
src/
  lib.rs                                      62
  test_support.rs                             40  [test]
  call/                                     1534  (9 fichiers)
    edge.rs                                  107
    from_hir.rs                              424
    mod.rs                                    25
    param_index.rs                           146
    resolve.rs                               284
    sites.rs                                 118
    suspending/                              430  (3 fichiers)
      derive.rs                              102
      mod.rs                                 265
      seed.rs                                 63
  cfg/                                       763  (3 fichiers)
    descent.rs                               384
    mod.rs                                    15
    unwind.rs                                364
  int/                                       305  (4 fichiers)
    const_eval.rs                            126
    mod.rs                                    38
    transfers.rs                             106
    ty_range.rs                               35
  loops/                                     860  (5 fichiers)
    canon.rs                                 262
    counted.rs                               310
    cursor.rs                                259
    mod.rs                                    29
    tests.rs                                 289  [test]
  ownership/                                2782  (14 fichiers)
    escape.rs                                104
    index_only.rs                            116
    mod.rs                                    46
    rc.rs                                    390
    reclaim.rs                               353
    retention.rs                             428
    strings.rs                               110
    param/                                  1176  (6 fichiers)
      keep.rs                                225
      mod.rs                                  22
      store_away.rs                          422
      capture/                               457  (2 fichiers)
        mod.rs                               192
        walk.rs                              265
      store_away/                             50  (1 fichiers)
        launch.rs                             50
    retention/                                59  (1 fichiers)
      testing.rs                              59
  place/                                     564  (7 fichiers)
    addr_taken.rs                             79
    alias.rs                                 130
    counts.rs                                 53
    index.rs                                 127
    mod.rs                                    41
    receiver.rs                               74
    root.rs                                   60
```

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Cross-phase order: `alloc_routing` after `uninit_alloc`, `trip_count` after `auto_vectorize`, `realloc_idiom` after `drop_insertion` | Stated in row comments only; not `provides` / `requires` edges | Declared `requires` / `provides` on the rows in `hir_analyses/schedule.rs` and `hir_passes/transforms_schedule/` so the kernel `Pipeline` validates them |
| Four schedules as four `Pipeline`s | Order across tables is checked by `whole_order`, not by one schedule | A single cross-table `Pipeline` in `axle_sema_kernel::pass` |
| Hand-placed steps (stages 0–4, 6–9, 11–13, 16) | Ordered by statements in Rust bodies, outside the kernel driver; not in the observer | Rows in a schedule table; `check_pass_is_scheduled.sh` rejects new ones until then |
| `class_invariants` bit | Raised by hand in its pass body; no schedule row | A row with `flips = class_invariants` in the analyses table |
