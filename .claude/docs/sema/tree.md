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
| `hir_checks/` | 9 201 | 65 | Diagnostic-only walkers. Supplies 24 rows of the check table and 2 post-analyses steps. |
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
| 422 | `crates/2-sema/axle_sema/src/error/code.rs` |
| 590 | `crates/2-sema/axle_sema/src/hir_builder/expr/mem/collections.rs` |
| 574 | `crates/2-sema/axle_sema/src/pretty/hir_dump/expr.rs` |
| 450 | `crates/2-sema/axle_sema/src/hir_passes/loops/licm/invariance.rs` |
| 447 | `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elements/elem_ownership.rs` |
| 437 | `crates/2-sema/axle_sema/src/hir_passes/loops/auto_vectorize/emit.rs` |
| 401 | `crates/2-sema/axle_sema/src/hir_checks/exceptions/exception_check.rs` |

Two of these are allowlisted organic (`hir_dump/expr.rs`,
`collections.rs`); the rest sit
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
| 1b | `site_constructor::run` — the constructor each compiler-built allocation site runs | 1 | hand | ✅ |
| 2 | `synth_dtor::run` | 1 | hand | ✅ |
| 3 | `bound_dispatch::run`, then `object_sharing::run` | 2 | hand | ✅ |
| 4 | `stamp_crate_symbols` (workspace only) | 1 | hand | ✅ |
| 5 | pre-check transforms | 9 | `Pipeline` (`pre_check::pre_check_schedule`) | ✅ per row |
| 6 | `returns_owned_string::compute` | 1 | hand | ✅ |
| 7 | `upsert_idiom::run` | 1 | hand | ✅ |
| 8 | `string_acquire::run` | 1 | hand | ✅ |
| 9 | `returns_owned_string::compute` (after `string-acquire`) | 1 | hand | ✅ |
| 10 | `materialize_temps::run` | 1 | hand | ✅ |
| 11 | blocking checks + interleaved transforms | 35 | `Pipeline` (`checks_schedule`) | ✅ per row |
| 12 | `ffi_string_ownership::compute` | 1 | hand | ❌ |
| 13 | `ffi_string_ownership::compute_array_elems` | 1 | hand | ❌ |
| 14 | `async_lowering::run` (only when the build emits code, `LoweringOptions::emits_code`; off on the LSP path) | 1 | hand | ❌ |
| 14b | `reach::run` (only for a binary, `UnreachedBodies::Dropped`): stamps and strips the functions the entry cannot reach | 1 | hand | ✅ |
| 15 | post-check transforms | 16 | `Pipeline` (`post_check::post_check_schedule`) | ✅ per row |
| 16 | analyses | 63 | `Pipeline` (`hir_analyses::schedule`) | ✅ per row |
| 17 | `assert_invariants` (debug builds only), then `value_trait_use` + `trait_field_gate` (only when the entry point is required and not a stdlib module), then `trait_handle_dispatch` (always) | 4 | hand | ❌ |

Stages 11–13 and 16 do not appear in `axle build --verbose`. They hold seven
steps with no timing row: three in stages 11–13 and four in stage 16.

### Stage 11 — blocking checks (35 rows)

26 diagnostic-only checks (`main_present` among them, gated) and 9
HIR-rewriting transforms, interleaved:

```
⟂payload_binder_move
ownership · ⟂own_arg_temps · ⟂param_rc_convention · ⟂local_nullability
⟂refcount_balance · ⟂shared_trait_call · ⟂drop_insertion · ⟂shared_trait_destroy
exception_check · flow · ctor_field_init · return_type
⟂return_widening · range_check · double_await · async_check · closeable_check
closure_capture · trait_edge_arity · trait_conformance · impl_method_ambiguity · impl_target_shape
impl_unsupported_call · type_circuit · enum_payload · nullable_repr · shared_value_type
extern_layout · catalogued_import · unsupported_features · aggregate_equality
print_args · allocation_count
main_present(gated)
```

`⟂` marks a rewriting transform. `drop_insertion` both rewrites and pushes
errors. `main_present` gates on the entry point (required, and not a stdlib
module); the two shared-dispatch transforms gate on `!is_stdlib_module`.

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
narrowing_roundtrip · may_throw_post_fault · call_effects_post_fault · positive_range
loop_invariant_divisor · main_signature · tail_expr · param_abi_attrs
param_ref_attrs · load_abi_attrs · inline_decision · subclass_closure
trait_dispatch_rows · thread_locality · trait_box_synth · trait_impl_closure
rtti_layout · field_inline · field_layout · shared_weak_usage
loop_bounds_hoist · intrinsic_lowering · atomic_lowering · join_release
thread_result_release · address_taken · nonneg_params · short_trip
array_count_check_downgrade · assume_utility · access_bytes · monitor_exclusion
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
2. **The blocking-check table** — the 24 `hir_checks` rows.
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
`Pipeline`s, so `alloc_routing` after the `unzeroed_alloc` transform, `trip_count`
after `auto_vectorize` and `realloc_idiom` after `drop_insertion` are prose in a
row comment rather than `provides` edges. Their *order* is nonetheless checked as
one sequence — `hir_builder::pipeline::whole_order` concatenates the four tables'
`OrderSpec`s once per process, which is the scope at which the two tier rules
mean anything.

The tier is claimed only by the twenty-one transforms (`Transform::tier`), where two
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
| `-O1` *(default)* | all twenty-one | the canonicalisation spec + the cost-model `inline` | `Less` |
| `-O2` / `-O3` | all twenty-one | `-O2` / `-O3` | `Default` / `Aggressive` |

`OptLevel` is defined in `crates/3-codegen/axle_codegen/src/config.rs`; the
questions it answers are asked apart so a call site says which it means:
`OptLevel::runs_ir_pipeline()` is "any LLVM IR pass runs" (`-O ≥ 1`),
`OptLevel::runs_optimiser()` is "the LLVM optimiser runs" (`-O ≥ 2`), and
`OptLevel::runs_cost_model_inliner()` is "LLVM's inliner runs" (`-O ≥ 1`).
`-O1` answers yes to the first and the third and no to the second; `-O0` to none.
The pass
strings live in [`../codegen/optimization/overview.md`](../codegen/optimization/overview.md).

`OptLevel::enables_hir_transforms()` is the floor switch, threaded through
`AnalyzeOptions::optional_passes` → `LowerCtx` → `PipelineConfig`. It is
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
  lib.rs                                      81
  assignability/                             640  (2 fichiers)
    mod.rs                                   294
    rules.rs                                 346
  error/                                    4476  (26 fichiers)
    code.rs                                  407
    code_wire.rs                              60
    diag.rs                                  168
    mod.rs                                    25
    msg/                                    3816  (22 fichiers)
      access.rs                              241
      annotation.rs                          229
      arith.rs                               130
      async_rules.rs                         194
      bounds.rs                               49
      concurrency.rs                         139
      exception.rs                           128
      flow.rs                                410
      globals.rs                              37
      internal.rs                            205
      layout.rs                              159
      memory.rs                               85
      mod.rs                                  27
      name.rs                                217
      oop.rs                                 433
      ownership.rs                           185
      pattern.rs                              75
      simd.rs                                157
      target.rs                               64
      tuple.rs                                55
      types.rs                               434
      unsupported.rs                         163
  hir_analyses/                            41803  (286 fichiers)
    mod.rs                                   143
    schedule.rs                              387
    schedule_bounds.rs                       108
    schedule_row.rs                           94
    abi/                                    1117  (6 fichiers)
      load_abi_attrs.rs                      229
      main_signature.rs                       19
      mod.rs                                   9
      param_abi_attrs.rs                     375
      param_ref_attrs.rs                      93
      param_ref_walk.rs                      392
    arithmetic/                             2090  (20 fichiers)
      div_guard.rs                           126
      loop_invariant_divisor.rs              242
      mod.rs                                  16
      positive_range.rs                      110
      scalar_signedness.rs                   113
      assume_utility/                        761  (6 fichiers)
        filter.rs                            130
        mod.rs                                56
        run.rs                                29
        tested.rs                            199
        tests.rs                             441  [test]
        verdict.rs                           347
      index_signedness/                      264  (4 fichiers)
        mod.rs                                39
        nonneg.rs                            104
        run.rs                                32
        stamp.rs                              89
      nonneg_params/                         458  (5 fichiers)
        call_sites.rs                        109
        mod.rs                                60
        plan.rs                              152
        tests.rs                             268  [test]
        tours.rs                             137
    bounds/                                18114  (115 fichiers)
      bounds_dom.rs                          384
      mod.rs                                  19
      narrowing_roundtrip.rs                  60
      accessor_coalesce/                     415  (3 fichiers)
        mod.rs                                45
        rewrite.rs                           234
        shape.rs                             136
      bounds_dom/                            351  (1 fichiers)
        sig.rs                               351
      bounds_redundancy/                     950  (7 fichiers)
        access.rs                            114
        miss.rs                              129
        mod.rs                                70
        run.rs                               152
        scan.rs                              368
        spine.rs                             117
        scan/                                  0  (1 fichiers)
          tests.rs                           176  [test]
      range/                                3220  (23 fichiers)
        callees.rs                           122
        carry.rs                             165
        collect.rs                           195
        ctx.rs                               213
        driver.rs                            139
        env.rs                               123
        eval.rs                              411
        eval_pure.rs                          69
        interp.rs                            354
        jumps.rs                             109
        loop_guard.rs                         94
        mod.rs                                45
        narrow.rs                            144
        place.rs                             111
        remainder.rs                          80
        try_catch.rs                          70
        sealed_tables/                       776  (7 fichiers)
          declared.rs                        232
          inductive.rs                        71
          mod.rs                              32
          ranges.rs                           63
          tests.rs                           787  [test]
          unbound.rs                          23
          uses.rs                            355
      relational/                          12715  (78 fichiers)
        methods.rs                            69
        mod.rs                                96
        run.rs                               260
        test_support.rs                      228  [test]
        trace.rs                             303  [test]
        container/                          1548  (8 fichiers)
          bare_term.rs                        26
          field_write.rs                     108
          grow.rs                            313
          grow_precondition.rs               358
          mod.rs                              23
          positivity.rs                      269
          positivity_discharge.rs            256
          positivity_local.rs                195
        dataflow/                           1354  (7 fichiers)
          flow.rs                            417
          merge.rs                            65
          mod.rs                              16
          nonneg.rs                          236
          read_solved.rs                     286
          units.rs                           210
          width_stamp.rs                     124
        domain/                              816  (6 fichiers)
          decompose.rs                        25
          mod.rs                              12
          terms.rs                           237
          ty_facts.rs                         53
          decompose/                         489  (2 fichiers)
            conditions.rs                    130
            operands.rs                      359
        fault/                              1884  (16 fichiers)
          fault_summary.rs                   148
          mod.rs                              12
          fault_lower/                      1312  (10 fichiers)
            guard.rs                         145
            kill.rs                          262
            lower.rs                         253
            mod.rs                            57
            recognise.rs                     270
            route.rs                         209
            run.rs                            45
            splice.rs                         71
            test_support.rs                   23  [test]
            write.rs                         497  [test]
          interproc_fault/                   412  (4 fichiers)
            call_site.rs                     158
            entry.rs                         159
            mod.rs                            43
            receiver.rs                       52
        graph/                              2749  (14 fichiers)
          cfg.rs                             450
          cfg_types.rs                       267
          extract.rs                         413
          field_barrier.rs                   305
          mod.rs                              16
          record.rs                          177
          seed.rs                            131
          cfg/                               990  (7 fichiers)
            access_fact.rs                    55
            expr.rs                          267
            queries.rs                       133
            shape.rs                         113
            stmt.rs                          422
            tests.rs                         540  [test]
            wire.rs                          121  [test]
        interproc/                          2589  (12 fichiers)
          accessor_stamp.rs                  102
          interface.rs                       145
          mod.rs                              18
          sealed_callees.rs                  278
          size_ctx.rs                        365
          whole_program.rs                    46
          size_effect/                       672  (2 fichiers)
            derive.rs                        364
            mod.rs                           308
          whole_program/                     963  (4 fichiers)
            fixpoint.rs                      445
            keys.rs                          131
            propose.rs                       249
            sites.rs                         138
        invariant/                          1350  (10 fichiers)
          class_invariant.rs                  74
          consume.rs                         155
          external_write.rs                  110
          field_mutation.rs                   98
          invariant.rs                       435
          invariant_solve.rs                 175
          literal_writes.rs                  194
          mod.rs                              32
          place_inv.rs                        28
          static_lengths.rs                   49
    dispatch/                                777  (10 fichiers)
      atomic_lowering.rs                      32
      inline_decision.rs                     237
      intrinsic_lowering.rs                   35
      mod.rs                                  17
      site_constructor.rs                     97
      subclass_closure.rs                    151
      template_body.rs                        80
      trait_box_synth.rs                      38
      trait_dispatch_rows.rs                  39
      trait_impl_closure.rs                   51
    effects/                                2727  (18 fichiers)
      arena_usage.rs                          48
      call_effects.rs                        446
      cold_fn.rs                             220
      error_numbering.rs                      33
      hash_key_usage.rs                       93
      may_throw.rs                           271
      mod.rs                                  19
      nofree.rs                              277
      purity.rs                              347
      tail_call.rs                           125
      tail_expr.rs                            70
      termination/                           778  (7 fichiers)
        call_edges.rs                         61
        compute.rs                           135
        counted_for.rs                       201
        loop_class.rs                         81
        mod.rs                                53
        tests.rs                             529  [test]
        walker.rs                            247
    layout/                                 1786  (11 fichiers)
      access_align.rs                        273
      access_bytes.rs                        222
      mod.rs                                  13
      rtti_layout.rs                         243
      field_inline/                          721  (4 fichiers)
        gate.rs                              206
        mod.rs                                75
        run.rs                                53
        scan.rs                              387
      field_layout/                          314  (3 fichiers)
        mod.rs                                44
        rank.rs                              129
        slots.rs                             141
    length/                                 1131  (12 fichiers)
      buf_count.rs                            64
      len_source.rs                          294
      mod.rs                                  11
      buf_count/                               0  (1 fichiers)
        tests.rs                             170  [test]
      field_len/                             762  (7 fichiers)
        candidates.rs                        107
        constructors.rs                      187
        count.rs                              82
        mod.rs                                71
        scan.rs                              221
        stamp.rs                              94
        tests.rs                             577  [test]
      len_source/                              0  (1 fichiers)
        tests.rs                             291  [test]
    loops/                                  4413  (33 fichiers)
      loop_shape.rs                          106
      mod.rs                                  18
      short_trip.rs                          221
      trip_count.rs                          141
      unpredictable_branch.rs                 72
      loop_bounds_hoist/                    2759  (16 fichiers)
        base.rs                              190
        bound_invariance.rs                   80
        callee_stores.rs                     135
        exactness.rs                          72
        groups.rs                            358
        keys.rs                              171
        mod.rs                                68
        nest.rs                              418
        run.rs                               181
        scan.rs                              254
        sites.rs                             243
        stable_callees.rs                    189
        unconditional.rs                     220
        verdict.rs                            87
        writes.rs                             93
        exactness/                             0  (1 fichiers)
          tests.rs                           167  [test]
      loop_unroll/                          1096  (11 fichiers)
        annotator.rs                          86
        boost_cost.rs                         56
        decide.rs                            110
        mod.rs                                42
        nested.rs                             79
        random_access.rs                     393
        small_unroll.rs                       24
        strided.rs                           153
        vector_main.rs                        50
        verdict.rs                           103
        decide/                                0  (1 fichiers)
          tests.rs                           320  [test]
      short_trip/                              0  (1 fichiers)
        tests.rs                             421  [test]
    memory/                                 6032  (40 fichiers)
      address_taken.rs                       201
      array_count_check_downgrade.rs          90
      ctor_init.rs                           201
      join_release.rs                         55
      launch_result.rs                        44
      mod.rs                                  24
      monitor_exclusion.rs                   128
      returns_owned_string.rs                262
      shared_weak_usage.rs                    91
      string_accumulator.rs                  234
      thread_result_release.rs               119
      zero_init.rs                           100
      alloc_routing/                         642  (5 fichiers)
        fill_tier.rs                          26
        mod.rs                                24
        router.rs                            157
        strategy.rs                          435
        tests.rs                             467  [test]
      ffi_string_ownership/                 1468  (7 fichiers)
        candidates.rs                         95
        disqualify.rs                        384
        facts.rs                             270
        mod.rs                                58
        run.rs                                48
        array_elems/                         613  (2 fichiers)
          disqualify.rs                      408
          mod.rs                             205
      launch_result/                         696  (4 fichiers)
        awaited.rs                           336
        proofs.rs                            302
        release.rs                            58
        tests.rs                             159  [test]
      loop_arena_scope/                      691  (6 fichiers)
        annotate.rs                          139
        checker.rs                           222
        mod.rs                                53
        origin.rs                            236
        run.rs                                41
        tests.rs                             690  [test]
      thread_locality/                       986  (6 fichiers)
        cause.rs                              88
        field_types.rs                       167
        mod.rs                                54
        run.rs                                42
        seed.rs                              363
        stamp.rs                             272
    shared/                                 2884  (17 fichiers)
      call_graph.rs                           70
      callee_lists.rs                         80
      div_facts.rs                           166
      enumerated_calls.rs                    251
      inline_expansion.rs                    142
      mod.rs                                  20
      mul_induction.rs                       273
      nonneg_facts.rs                        190
      purity_compose.rs                      115
      return_summary.rs                      311
      handle_flow/                          1266  (7 fichiers)
        flow.rs                              292
        handles.rs                            95
        mod.rs                               138
        summary.rs                            54
        walk.rs                              403
        walk/                                284  (2 fichiers)
          alias.rs                           126
          control.rs                         158
  hir_builder/                             49086  (291 fichiers)
    api.rs                                   429
    declaration_visitor.rs                   117
    mod.rs                                    58
    module_key.rs                             46
    rebound.rs                               121
    scope.rs                                 189
    annotation/                              648  (7 fichiers)
      binding.rs                              40
      members.rs                              83
      mod.rs                                  64
      report.rs                              113
      resolve.rs                              81
      site.rs                                 93
      vocabulary.rs                          174
    bounds/                                 1107  (6 fichiers)
      infer.rs                                90
      infer_tests.rs                         374
      mod.rs                                 209
      propagate.rs                           170
      scope.rs                               264
      tests.rs                               306  [test]
    ctx/                                    1861  (12 fichiers)
      callable.rs                            111
      crate_ctx.rs                            91
      diagnostics.rs                         111
      function_ctx.rs                        148
      generics.rs                            192
      lower_ctx.rs                           400
      mod.rs                                  29
      options.rs                             224
      scope_doors.rs                         128
      snapshot.rs                            166
      synthesis_guards.rs                    119
      type_declarations.rs                   142
    expr/                                  18198  (114 fichiers)
      layout_query.rs                        154
      mod.rs                                 382
      tests.rs                               324  [test]
      thin_fn.rs                             176
      access_grp/                            930  (5 fichiers)
        access.rs                            387
        builtin_property_lowering.rs          86
        lvalue.rs                            327
        mod.rs                                13
        pointer_ops.rs                       117
      assignment/                            811  (5 fichiers)
        classify.rs                           47
        compound.rs                          256
        mod.rs                               220
        narrowing.rs                          93
        rmw.rs                               195
      binary/                               1387  (10 fichiers)
        arith.rs                             227
        bit.rs                                98
        bit_tests.rs                         316
        bit_vector.rs                        120
        cmp.rs                               195
        dispatch.rs                          143
        logic.rs                              42
        mod.rs                                73
        range.rs                              81
        shift_count.rs                        92
      coerce/                               1839  (10 fichiers)
        cast_classify.rs                     211
        const_int.rs                          86
        fn_ptr_cast.rs                        63
        into_slot.rs                         297
        mod.rs                                21
        string_concat.rs                     226
        struct_value.rs                       51
        type_ops.rs                          276
        type_ops_tests.rs                    453
        unary.rs                             155
      ctrl/                                 2040  (10 fichiers)
        catch_expr.rs                        211
        lambda.rs                            304
        lambda_capture.rs                    222
        match_type.rs                        141
        mod.rs                               100
        match_expr/                         1062  (5 fichiers)
          exhaustive.rs                      255
          mod.rs                             278
          pattern_lower.rs                   380
          pattern_variant.rs                 149
          tests.rs                           598  [test]
      dispatch/                             6628  (53 fichiers)
        concurrency.rs                       156
        mod.rs                                 6
        calls/                              6466  (51 fichiers)
          called_method.rs                    19
          method.rs                          344
          mod.rs                              49
          thread_call.rs                      87
          args/                              963  (6 fichiers)
            arg_slots.rs                     154
            mod.rs                            23
            named_args.rs                    146
            resolution.rs                    192
            return_ty.rs                     141
            signature.rs                     307
          intrinsics/                       2642  (22 fichiers)
            async_call.rs                    102
            checked_narrow.rs                139
            mod.rs                            25
            primitives.rs                    146
            shared_call.rs                   156
            task_methods.rs                   90
            unchecked_index.rs               199
            weak_call.rs                      27
            word_access.rs                   168
            vector_builtins/                1590  (13 fichiers)
              blend.rs                        70
              convert.rs                     154
              helpers.rs                     119
              instance.rs                    227
              lane.rs                        119
              lanewise.rs                    103
              mask.rs                         55
              memory.rs                      110
              mod.rs                         144
              shape.rs                       186
              shuffle.rs                      90
              splat.rs                       101
              type_receiver.rs               112
          method/                            689  (6 fichiers)
            finish.rs                        163
            safe_method.rs                    47
            safe_nav.rs                      149
            shared_receiver.rs                85
            static_call.rs                   210
            struct_receiver.rs                35
          path/                              677  (4 fichiers)
            enum_ctor.rs                     140
            free_function.rs                 314
            mod.rs                            12
            scoped_call.rs                   211
          tests/                             727  (4 fichiers)  [test]
            function_calls.rs                 45
            handle_verbs.rs                  135
            method_dispatch.rs               523
            mod.rs                            24
          traits/                            996  (5 fichiers)
            mod.rs                            13
            trait_dispatch.rs                199
            trait_fallback.rs                170
            trait_box/                       614  (2 fichiers)
              mod.rs                         292
              synth.rs                       322
      leaves/                                739  (5 fichiers)
        identifier.rs                        204
        literals.rs                          169
        mod.rs                                 8
        scoped_path.rs                       301
        self_expr.rs                          57
      mem/                                  3112  (12 fichiers)
        allocation.rs                        305
        allocation_tests.rs                  151
        array_buf_binding.rs                 188
        array_concat.rs                      338
        array_repeat.rs                      272
        collections.rs                       348
        collections_tests.rs                 571
        ctor_check.rs                        335
        mod.rs                                18
        ownership_verbs.rs                    67
        shared_array.rs                      107
        struct_literal.rs                    412
    function/                               1459  (10 fichiers)
      builder.rs                             356
      declared.rs                             78
      field_defaults.rs                      147
      implicit_super.rs                       71
      lower_param.rs                          62
      mod.rs                                 304
      receiver.rs                            178
      throws.rs                               21
      trait_methods.rs                       193
      upsert_role.rs                          49
    int_eval/                                186  (2 fichiers)
      limits.rs                               27
      mod.rs                                 159
    narrowing/                               434  (5 fichiers)
      mod.rs                                  25
      null_propagate.rs                      108
      null_scope.rs                          118
      type_propagate.rs                       88
      type_scope.rs                           95
    passes/                                 4746  (25 fichiers)
      annotation_check.rs                     76
      annotation_check_tests.rs              320
      class_statics.rs                        65
      declared_bindings.rs                    86
      field_layouts.rs                       130
      folded_const.rs                        114
      global_const_eval.rs                   317
      global_const_eval_tests.rs             542
      global_const_fold.rs                   305
      global_const_literals.rs               156
      global_const_operands.rs                87
      global_constants.rs                    169
      inheritance_check.rs                   175
      link_libs.rs                            27
      lower_decls.rs                         416
      method_tables.rs                        49
      mod.rs                                 229
      native_symbol_collision.rs              77
      preregister_ids.rs                     296
      preregister_reserve.rs                 169
      preregister_signatures.rs              344
      register_refusals.rs                   115
      target_filter.rs                       279
      use_tree.rs                            129
      xcrate.rs                               74
    pipeline/                               1281  (8 fichiers)
      checks_schedule.rs                     314
      clean_program.rs                       276
      exports.rs                             245
      front.rs                               115
      mod.rs                                  16
      orchestrate.rs                         178
      support.rs                              48
      whole_order.rs                          89
    stdlib_class/                           8247  (40 fichiers)
      abstract_instances.rs                   85
      body_remap.rs                          161
      ctor_shape.rs                          136
      definition.rs                          103
      free_function.rs                       221
      generic_template.rs                    341
      handle_verdict.rs                      156
      mod.rs                                 179
      native_fn.rs                           183
      register.rs                            366
      register_dtor.rs                        69
      register_methods.rs                    112
      synthesize.rs                          406
      synthesize_const.rs                     72
      synthesize_struct.rs                   130
      synthesize_tests.rs                    465
      synthesize_trait.rs                    203
      type_ref.rs                            198
      instantiate/                          4661  (22 fichiers)
        args.rs                              156
        body_subst.rs                        108
        bounds.rs                            360
        build.rs                             375
        element_ownership.rs                 369
        element_reclaim.rs                   432
        free_fn.rs                           202
        match_type_fold.rs                   135
        method_clone.rs                      326
        mint.rs                              163
        mod.rs                               323
        queries.rs                            82
        rebinding.rs                         174
        respecialise.rs                       64
        slot_ownership.rs                    137
        subst.rs                             227
        table_rebuild.rs                      84
        tests.rs                             124  [test]
        when_materialise.rs                  118
        fuse_entries/                        826  (3 fichiers)
          mod.rs                             255
          rewrite.rs                         395
          verify.rs                          176
    stmt/                                   2717  (18 fichiers)
      block.rs                               113
      defer.rs                                15
      destructure.rs                         166
      drop_statement.rs                       31
      exceptions.rs                          270
      if_stmt.rs                              67
      loops.rs                               341
      mod.rs                                 186
      nested.rs                               67
      release_slot.rs                        135
      return_stmt.rs                          43
      super_call.rs                          173
      synchronized.rs                         94
      var_decl.rs                            299
      loops/                                 717  (4 fichiers)
        for_of_array.rs                      202
        for_of_iteration.rs                  278
        for_of_protocol.rs                   151
        synthetic.rs                          86
    synth_dtor/                             1504  (7 fichiers)
      field_cleanup.rs                       311
      mod.rs                                 325
      owned_string_fields.rs                 321
      plan.rs                                254
      shared_slots.rs                        141
      stamp.rs                               152
      tests.rs                               527  [test]
    synthesis/                               529  (2 fichiers)
      mod.rs                                 273
      referenced_types.rs                    256
    tables/                                  832  (4 fichiers)
      exports.rs                             167
      mod.rs                                  29
      names.rs                               366
      signatures.rs                          270
    type_def/                               3515  (19 fichiers)
      alias.rs                                20
      class.rs                               271
      class_inherit.rs                       218
      class_methods.rs                       285
      enum_.rs                               258
      field_default.rs                       234
      layout.rs                               74
      layout_decl.rs                          69
      mod.rs                                 140
      struct_.rs                             134
      supertypes.rs                           77
      trait_def.rs                           135
      trait_default.rs                       226
      trait_default_carry.rs                 309
      trait_default_metadata.rs              209
      trait_default_value.rs                 262
      trait_impl.rs                          277
      trait_source.rs                        163
      when_methods.rs                        154
    types/                                   678  (5 fichiers)
      mod.rs                                 245
      named_refs.rs                           67
      names.rs                                58
      resolve_ctx.rs                         308
      tests.rs                               303  [test]
    visibility/                              184  (1 fichiers)
      mod.rs                                 184
  hir_checks/                              10778  (78 fichiers)
    allocation_count.rs                       94
    harness.rs                                28
    impl_method_ambiguity.rs                  29
    impl_target_shape.rs                      48
    impl_unsupported_call.rs                 131
    main_present.rs                           63
    mod.rs                                    53
    unsupported_features.rs                  150
    zero_init_owner.rs                        90
    concurrency/                            1779  (12 fichiers)
      async_check.rs                          97
      closure_capture.rs                     199
      double_await.rs                         27
      handle_origins.rs                      373
      mod.rs                                  15
      type_reach.rs                          135
      async_check/                           933  (5 fichiers)
        async_callee_name.rs                  53
        async_cleanup.rs                      95
        async_rules.rs                       422
        lent_launch.rs                       363
        tests.rs                            1025  [test]
      double_await/                            0  (1 fichiers)
        tests.rs                             769  [test]
    ctor_field_init/                         634  (5 fichiers)
      fields.rs                               81
      mod.rs                                  48
      no_constructor.rs                       53
      rules.rs                                87
      walk.rs                                365
    exceptions/                              583  (4 fichiers)
      exception_check.rs                     370
      mod.rs                                  11
      type_circuit.rs                         86
      exception_check/                       116  (1 fichiers)
        throwable_operands.rs                116
    ffi/                                     377  (3 fichiers)
      catalogued_import.rs                   149
      extern_layout.rs                       219
      mod.rs                                   9
    flow/                                    878  (8 fichiers)
      bare_return.rs                          32
      bool_condition.rs                       95
      break_continue.rs                      125
      mod.rs                                  41
      reachable_return.rs                     35
      definite_assignment/                   550  (3 fichiers)
        assign_target.rs                      37
        collect.rs                           144
        mod.rs                               369
    ownership/                              4303  (22 fichiers)
      borrow_escape.rs                       295
      closeable_check.rs                     236
      mod.rs                                  42
      mut_struct.rs                          164
      mutate.rs                               78
      projection.rs                           40
      receiver_move.rs                       231
      receiver_mut.rs                        215
      flow/                                 3002  (14 fichiers)
        binders.rs                           215
        diagnostics.rs                       232
        element_views.rs                     119
        explicit_drops.rs                     56
        field_aliases.rs                     113
        field_chain.rs                        96
        mod.rs                               132
        state.rs                             427
        tracker.rs                           236
        transfers.rs                         334
        walk/                               1042  (4 fichiers)
          branches.rs                        177
          expr.rs                            386
          mod.rs                             125
          stmt.rs                            354
    traits/                                  876  (7 fichiers)
      edge_arity.rs                          129
      mod.rs                                  16
      trait_binding.rs                       107
      trait_conformance.rs                   332
      trait_field_gate.rs                     93
      trait_handle_dispatch.rs               119
      value_trait_use.rs                      80
    types/                                   662  (8 fichiers)
      aggregate_equality.rs                  145
      enum_payload.rs                         45
      mod.rs                                  18
      nullable_repr.rs                       148
      print_args.rs                           63
      range_check.rs                          80
      return_type.rs                         108
      shared_value_type.rs                    55
  hir_passes/                              40568  (233 fichiers)
    mod.rs                                    56
    pipeline.rs                              275
    temp_local.rs                            114
    transform.rs                             242
    branch_outline/                          736  (5 fichiers)
      extract.rs                             248
      mod.rs                                  32
      pass.rs                                 59
      region.rs                              397
      tests.rs                               377  [test]
    concurrency/                            2254  (10 fichiers)
      mod.rs                                   4
      async_lowering/                       2250  (9 fichiers)
        extract.rs                           100
        frame.rs                             194
        frame_release.rs                     266
        mod.rs                               353
        normalize.rs                         278
        release_nulling.rs                   346
        rewrite.rs                           232
        segments/                            481  (2 fichiers)
          dispatch.rs                         94
          mod.rs                             387
    dispatch/                               2277  (13 fichiers)
      bound_dispatch.rs                      223
      mod.rs                                  11
      shared_trait_call.rs                   289
      shared_trait_destroy.rs                238
      sole_class_bodies.rs                   101
      ctor_inline/                           434  (2 fichiers)
        mod.rs                               363
        substitute.rs                         71
      factory_inline/                        264  (1 fichiers)
        mod.rs                               264
      inline_trivial/                        409  (2 fichiers)
        mod.rs                               356
        substitute.rs                         53
      param_passing/                         308  (3 fichiers)
        lend.rs                              155
        mod.rs                                33
        stamp.rs                             120
    idioms/                                 3868  (19 fichiers)
      mod.rs                                   7
      array_idioms/                         1584  (7 fichiers)
        alias.rs                             256
        array_move.rs                        182
        calloc_elision.rs                    181
        fission.rs                           177
        for_loop.rs                          126
        mod.rs                               271
        recognise.rs                         391
      realloc_idiom/                         868  (4 fichiers)
        mod.rs                               214
        places.rs                            359
        recognise.rs                         295
        tests.rs                            1215  [test]
      upsert_idiom/                         1409  (7 fichiers)
        inert.rs                             155
        mod.rs                               318
        recognise.rs                         240
        roles.rs                             201
        shape.rs                             170
        slot_preserving.rs                   325
        tests.rs                            1070  [test]
    loops/                                  4619  (24 fichiers)
      mod.rs                                   9
      auto_vectorize/                       1804  (8 fichiers)
        bounds.rs                            198
        emit.rs                              421
        legality.rs                           94
        mod.rs                               405
        node.rs                               99
        reduce.rs                            433
        refusal.rs                            74
        walk.rs                               80
      gather_prefetch/                       730  (4 fichiers)
        declared.rs                           68
        mod.rs                               323
        recognise.rs                         339
        tests.rs                            1022  [test]
      licm/                                  848  (3 fichiers)
        invariance.rs                        424
        load_hoist.rs                         48
        mod.rs                               376
      monotonic_break/                       456  (3 fichiers)
        mod.rs                               168
        pattern.rs                           224
        rewrite.rs                            64
      self_tail_call/                        772  (5 fichiers)
        eligibility.rs                       101
        journal.rs                            67
        mod.rs                                68
        rewrite.rs                           305
        transform.rs                         231
    memory/                                21054  (127 fichiers)
      alias_pair_journal.rs                   86
      exception_message.rs                   323
      materialize_temps.rs                   332
      mod.rs                                  24
      own_arg_temps.rs                       411
      param_rc_convention.rs                 367
      payload_binder_move.rs                 431
      ptr_offset.rs                          255
      refcount_balance.rs                    423
      drop_insertion/                      13123  (75 fichiers)
        awaited_tests.rs                     190  [test]
        driver.rs                            123
        exit_scene.rs                        293  [test]
        mod.rs                                82
        test_support.rs                      182  [test]
        tests.rs                            2032  [test]
        bindings/                           1804  (11 fichiers)
          borrow_alias.rs                     87
          classify.rs                        152
          explicit_free.rs                   215
          mod.rs                              16
          moved_out.rs                       368
          net_zero_alias.rs                   69
          own_params.rs                      398
          parked_locals.rs                   196
          reclaimable_ty.rs                   86
          sole_use_temps.rs                  128
          transferred.rs                      89
        elements/                           1998  (9 fichiers)
          binding_life.rs                    172
          deferred_buffer.rs                  92
          elem_disqualifier.rs               356
          elem_ownership.rs                  388
          element_reclaim.rs                 336
          fresh_arrays.rs                     57
          mod.rs                              19
          owned_array_producers.rs           170
          reclaim_proof.rs                   408
        fields/                              743  (3 fichiers)
          field_plan.rs                      386
          field_store.rs                     349
          mod.rs                               8
        handles/                             556  (3 fichiers)
          abandoned.rs                       341
          mod.rs                               9
          stores.rs                          206
        ledger/                             1226  (8 fichiers)
          acquisition.rs                     226
          mod.rs                              14
          release.rs                         438
          release_audit.rs                    94
          release_order.rs                   190
          scope.rs                            61
          withheld.rs                        118
          release/                            85  (1 fichiers)
            vocab.rs                          85
        program/                            1466  (9 fichiers)
          callee_returns.rs                  111
          closure_env.rs                     146
          collectors.rs                      284
          join_ownership.rs                   40
          mod.rs                              16
          owned_object.rs                    104
          program_facts.rs                   245
          program_tables.rs                   91
          returns_fresh.rs                   429
        reclaim/                            1633  (8 fichiers)
          aliasing.rs                        126
          local_cfg.rs                       371
          local_flow.rs                      246
          local_reclaim.rs                   362
          mod.rs                              14
          reassign.rs                        256
          shared_reclaim.rs                   73
          string_reclaim.rs                  185
        unwind/                              336  (4 fichiers)
          mod.rs                              10
          unwind_reach.rs                    185
          unwind_stamp.rs                     46
          unwind_withheld.rs                  95
        walk/                               3156  (14 fichiers)
          block_tail.rs                      354
          decl.rs                            385
          element_store.rs                   197
          emit_dec.rs                        260
          exit_retention.rs                  222
          first_store.rs                     146
          for_function.rs                    211
          mod.rs                              19
          return_exit.rs                     103
          rewrite.rs                         142
          stmt.rs                            286
          terminates.rs                       31
          walker.rs                          389
          walker_ops.rs                      411
      escape/                               3335  (25 fichiers)
        frame_confinement.rs                 111
        mod.rs                               178
        origin.rs                            144
        owned_stack.rs                       214
        owned_util.rs                        112
        promoter.rs                          162
        seal.rs                              163
        stamp.rs                              63
        tests.rs                            1396  [test]
        arena/                               790  (8 fichiers)
          mod.rs                              64
          promote.rs                         107
          frame_escape/                      619  (6 fichiers)
            assign.rs                         48
            classify.rs                       23
            collect.rs                        80
            mod.rs                            45
            visit.rs                         228
            walker.rs                        195
        collector/                           593  (2 fichiers)
          mod.rs                             285
          walk.rs                            308
        handover/                            805  (6 fichiers)
          entry.rs                           133
          fate.rs                            233
          last_use.rs                        306
          mod.rs                              32
          stamp.rs                           101
          tests.rs                           429  [test]
      object_sharing/                        496  (6 fichiers)
        families.rs                           68
        mod.rs                                50
        places.rs                             89
        source.rs                             82
        stamp.rs                              75
        walk.rs                              132
      slot_class/                            180  (2 fichiers)
        mod.rs                                93
        mutation_visitor.rs                   87
      string_acquire/                        521  (7 fichiers)
        container.rs                          37
        driver.rs                             45
        exception.rs                         155
        mod.rs                                41
        rewriter.rs                          243
        tests.rs                             305  [test]
        views.rs                             112  [test]
      unzeroed_alloc/                        747  (3 fichiers)
        detect.rs                            341
        local_uses.rs                        232
        mod.rs                               174
    nullability/                             595  (4 fichiers)
      local_nullability.rs                   308
      mod.rs                                   7
      param_nullability.rs                   213
      safe_field_narrow.rs                    67
    numeric/                                2571  (15 fichiers)
      abs_idiom.rs                           317
      const_fold.rs                          395
      mod.rs                                  11
      peephole.rs                            363
      return_widening.rs                     135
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
    reach/                                   406  (4 fichiers)
      mod.rs                                  55
      reached.rs                             145
      references.rs                           74
      type_edges.rs                          132
    redundancy/                              944  (5 fichiers)
      dce.rs                                 153
      mod.rs                                   5
      cse/                                   786  (3 fichiers)
        key.rs                               251
        mod.rs                               371
        writes.rs                            164
    transforms_schedule/                     557  (3 fichiers)
      mod.rs                                 193
      post_check.rs                          218
      pre_check.rs                           146
  pass/                                      292  (4 fichiers)
    facts.rs                                 100
    mod.rs                                    40
    report.rs                                 34
    watch.rs                                 118
  pretty/                                   1712  (8 fichiers)
    mod.rs                                   171
    hir_dump/                               1541  (7 fichiers)
      decisions.rs                           102
      expr.rs                                346
      forms.rs                               244
      loops.rs                                90
      mod.rs                                 315
      ops.rs                                  45
      stmt.rs                                399
  tests/                                   14833  (63 fichiers)  [test]
    accessor_coalesce.rs                     240
    array_literal_element_width.rs           325
    async_handle_move.rs                      88
    auto_vectorize_const_global_bound.rs      79
    drop_clears_the_field.rs                  58
    drop_places.rs                           156
    drop_refusals.rs                          67
    enum_payload_coercion.rs                  74
    enumerated_calls.rs                      103
    error_cases.rs                           398
    escape_stamp.rs                           94
    extern_layout.rs                         157
    field_inline.rs                          353
    for_of_iteration.rs                      407
    generic_application.rs                   539
    global_const_folding.rs                  292
    invariants.rs                            681
    local_nullability.rs                     402
    loop_hoist_displaced.rs                  434
    loop_hoist_purity.rs                     379
    match_scrutinee_release.rs                86
    method_return_summary.rs                 377
    mod.rs                                   225
    nesting_limits.rs                        111
    never_returning_call.rs                  191
    nullable_owner_release.rs                 99
    nullable_return_lift.rs                  109
    object_sharing.rs                        193
    ownership_verbs.rs                       201
    param_alias_release.rs                   368
    param_passing.rs                         180
    pipeline_gating.rs                        64
    reach.rs                                 197
    relational_class_invariant_stamp.rs      313
    relational_consume.rs                    223
    relational_interproc.rs                  232
    relational_invariant.rs                  568
    relational_unsat_state.rs                 94
    relational_whole_program.rs              276
    relational_write_shape.rs                310
    same_frame_try_release.rs                128
    sealed_callees.rs                        111
    short_trip_loops.rs                      110
    site_constructor.rs                      118
    slot_widening.rs                         184
    stdlib_factory_release.rs                 55
    store_consume.rs                         327
    strict_errors.rs                         167
    string_concat_fresh.rs                    55
    super_call_self_attrs.rs                  87
    tail_release_order.rs                     73
    unsafe_block_scope.rs                     47
    workspace.rs                             774
    workspace_traits.rs                      351
    core/                                   2503  (9 fichiers)
      control_flow.rs                        225
      declarations.rs                        616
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
  call/                                     1691  (10 fichiers)
    edge.rs                                  107
    from_hir.rs                              426
    mod.rs                                    26
    param_index.rs                           146
    resolve.rs                               318
    sites.rs                                 118
    trait_rows.rs                            120
    suspending/                              430  (3 fichiers)
      derive.rs                              102
      mod.rs                                 265
      seed.rs                                 63
  cfg/                                       764  (3 fichiers)
    descent.rs                               385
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
  ownership/                                3087  (17 fichiers)
    escape.rs                                104
    index_only.rs                            116
    mod.rs                                    46
    rc.rs                                    373
    reclaim.rs                               336
    retention.rs                             435
    strings.rs                               114
    param/                                  1503  (9 fichiers)
      keep.rs                                207
      mod.rs                                  22
      store_away.rs                          436
      capture/                               598  (2 fichiers)
        mod.rs                               266
        walk.rs                              332
      store_away/                            240  (4 fichiers)
        forward.rs                            78
        launch.rs                             50
        payload_transfer.rs                   42
        target.rs                             70
    retention/                                60  (1 fichiers)
      testing.rs                              60
  place/                                     835  (8 fichiers)
    addr_taken.rs                             79
    alias.rs                                 130
    counts.rs                                 53
    escape.rs                                270
    index.rs                                 127
    mod.rs                                    42
    receiver.rs                               74
    root.rs                                   60
```

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Cross-phase order: `alloc_routing` after `unzeroed_alloc`, `trip_count` after `auto_vectorize`, `realloc_idiom` after `drop_insertion` | Stated in row comments only; not `provides` / `requires` edges | Declared `requires` / `provides` on the rows in `hir_analyses/schedule.rs` and `hir_passes/transforms_schedule/` so the kernel `Pipeline` validates them |
| Four schedules as four `Pipeline`s | Order across tables is checked by `whole_order`, not by one schedule | A single cross-table `Pipeline` in `axle_sema_kernel::pass` |
| Hand-placed steps (stages 0–4, 6–9, 11–13, 16) | Ordered by statements in Rust bodies, outside the kernel driver; not in the observer | Rows in a schedule table; `check_pass_is_scheduled.sh` rejects new ones until then |
| `class_invariants` bit | Raised by hand in its pass body; no schedule row | A row with `flips = class_invariants` in the analyses table |
