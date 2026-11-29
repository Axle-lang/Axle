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
- **A table row is not a unit of work.** Rows range from one short file
  to 12 525 lines and 77 files (`relational`), and a row's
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
| `hir_passes/` | 31 328 | 167 | HIR-rewriting passes. Supplies the two transform tables, the ten transform rows of the check table, one row of the analyses table, and hand-placed steps. |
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
| 5 | pre-check transforms | 12 | `Pipeline` (`pre_check::pre_check_schedule`) | ✅ per row |
| 6 | `returns_owned_string::compute` | 1 | hand | ✅ |
| 7 | `upsert_idiom::run` | 1 | hand | ✅ |
| 8 | `string_acquire::run` | 1 | hand | ✅ |
| 9 | `returns_owned_string::compute` (after `string-acquire`) | 1 | hand | ✅ |
| 10 | `materialize_temps::run` | 1 | hand | ✅ |
| 10b | `reach::drop_unjudged` (only for a binary of several crates): stamps and strips the dependency bodies neither the entry nor the built crate reaches | 1 | hand | ✅ |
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

### Stage 11 — blocking checks (41 rows)

30 diagnostic-only checks (`main_present` among them, gated) and 11
HIR-rewriting transforms, interleaved:

```
⟂window_proof · window_contract
⟂payload_binder_move
ownership · ⟂own_arg_temps · ⟂rebound_shared_params · ⟂param_rc_convention · ⟂local_nullability
⟂refcount_balance · ⟂shared_trait_call · ⟂drop_insertion · ⟂shared_trait_destroy
exception_check · flow · ctor_field_init · return_type
⟂return_widening · range_check · double_await · async_check · closeable_check
closure_capture · trait_edge_arity · trait_conformance · impl_method_ambiguity · impl_target_shape
impl_unsupported_call · type_circuit · enum_payload · nullable_repr · shared_value_type
extern_layout · catalogued_import · bounded_foreign · unsupported_features · aggregate_equality
print_args · allocation_count
main_present(gated)
```

`⟂` marks a rewriting transform. `drop_insertion` both rewrites and pushes
errors. `main_present` gates on the entry point (required, and not a stdlib
module); the two shared-dispatch transforms gate on `!is_stdlib_module`.

### Stage 15 — analyses (61 rows)

The table holds **71 rows**; the count in the heading above is kept only so the
heading's anchor stays put.

```
error_numbering · may_throw · tail_call · call_effects · purity · termination
cold_fn · arena_usage · nofree · ctor_init · zero_init · loop_shape
alloc_routing · loop_arena_scope · trip_count · loop_unroll · len_source
field_len · index_signedness · scalar_signedness · div_guard · range
bounds_dom · bounds_redundancy · template_body · realloc_idiom · callee_writes
relational · accessor_shape · fault_lower · accessor_coalesce
narrowing_roundtrip · may_throw_post_fault · tail_call_post_fault
call_effects_post_fault · positive_range · loop_invariant_divisor
main_signature · tail_expr · param_abi_attrs · param_ref_attrs
load_abi_attrs · inline_decision · subclass_closure · trait_dispatch_rows
thread_locality · trait_box_synth · trait_impl_closure · rtti_layout
field_inline · field_layout · shared_weak_usage · callee_writes_final
loop_bounds_hoist · intrinsic_lowering · atomic_lowering · join_release
thread_result_release · abandoned_release · address_taken · call_convention
failure_record · nonneg_params · short_trip · unpredictable_branch
array_count_check_downgrade · assume_utility · mersenne_modulo · access_bytes
monitor_exclusion · hash_key_usage
```

Seven rows rewrite the HIR rather than only stamping it — `realloc_idiom` (whose
body lives in `hir_passes`), `fault_lower`, `accessor_coalesce`,
`narrowing_roundtrip`, `trait_box_synth`, `field_inline` and `mersenne_modulo` —
and are built from `RewritePass` so they declare what they destroy, each for a
reason written at its row. The other sixty-four are a `StampPass`, whose set is
empty by construction and has nothing to declare.

Twenty-eight rows carry `optional(…)` and are skipped at `-O0`. Flipping an
`AnalysesRun` bit is *not* what decides that: bitless rows such as `len_source`,
`scalar_signedness`, `trait_box_synth`, `join_release`, `thread_result_release`,
`abandoned_release`, `call_convention` and `access_bytes` are mandatory, each for
the reason its row comment states.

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
differential guards hold it to its word. Of the 71 analyses rows, the 43 mandatory
ones declare `Lower`; the 28 wrapped in `optional(…)` declare `Optimise` and are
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

The analyses honour the floor too: 28 of the 71 rows carry `optional(…)` and are
skipped at `-O0`, each because its own comment states the conservative default
its absent stamp leaves behind. The rows it skips are the heavy ones, so the
floor's run is shorter — which matters less for speed than for
what the instrument can answer: a floor that still ran the bounds-elision
analyses could not bisect a bug one of them caused.

The 43 that stay mandatory include bitless rows whose "no `AnalysesRun` bit" reads
like optionality and is not — among them `trait_box_synth`, which materialises the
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
`relational/interproc/whole_program.rs` + dir).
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
  assignability/                             620  (2 fichiers)
    mod.rs                                   319
    rules.rs                                 301
  error/                                    5135  (30 fichiers)
    code.rs                                  491
    code_wire.rs                              62
    diag.rs                                  168
    mod.rs                                    25
    msg/                                    4389  (26 fichiers)
      access.rs                              249
      annotation.rs                          229
      arith.rs                               137
      async_rules.rs                         194
      bounded.rs                              89
      bounds.rs                               49
      concurrency.rs                         150
      conversion.rs                           46
      exception.rs                           128
      flow.rs                                418
      globals.rs                              37
      integer_intent.rs                       24
      internal.rs                            320
      layout.rs                              159
      memory.rs                               85
      mod.rs                                  31
      name.rs                                239
      oop.rs                                 386
      ownership.rs                           364
      pattern.rs                              83
      simd.rs                                157
      target.rs                               64
      trait_binding.rs                        93
      tuple.rs                                55
      types.rs                               440
      unsupported.rs                         163
  hir_analyses/                            46203  (325 fichiers)
    mod.rs                                   147
    schedule.rs                              410
    schedule_bounds.rs                       132
    schedule_calls.rs                         69
    schedule_row.rs                           94
    abi/                                    1309  (9 fichiers)
      call_convention.rs                      70
      load_abi_attrs.rs                      230
      main_signature.rs                       19
      mod.rs                                  14
      param_abi_attrs.rs                     391
      param_ref_attrs.rs                     108
      param_ref_walk.rs                      392
      return_pointer_claim.rs                 33
      window_claims.rs                        52
    arithmetic/                             2232  (21 fichiers)
      div_guard.rs                           170
      loop_invariant_divisor.rs              246
      mod.rs                                  16
      positive_range.rs                      117
      scalar_signedness.rs                   114
      assume_utility/                        761  (6 fichiers)
        filter.rs                            130
        mod.rs                                56
        run.rs                                29
        tested.rs                            199
        tests.rs                             441  [test]
        verdict.rs                           347
      index_signedness/                      350  (5 fichiers)
        mod.rs                                46
        nonneg.rs                            104
        run.rs                                35
        stamp.rs                              95
        window_seed.rs                        70
      nonneg_params/                         458  (5 fichiers)
        call_sites.rs                        109
        mod.rs                                60
        plan.rs                              152
        tests.rs                             268  [test]
        tours.rs                             137
    bounds/                                20932  (136 fichiers)
      bounds_dom.rs                          406
      mod.rs                                  22
      narrowing_roundtrip.rs                  61
      accessor_coalesce/                     413  (3 fichiers)
        mod.rs                                45
        rewrite.rs                           231
        shape.rs                             137
      bounds_dom/                            359  (1 fichiers)
        sig.rs                               359
      bounds_redundancy/                     968  (7 fichiers)
        access.rs                            114
        miss.rs                              129
        mod.rs                                68
        run.rs                               152
        scan.rs                              375
        spine.rs                             130
        scan/                                  0  (1 fichiers)
          tests.rs                           176  [test]
      range/                                4163  (27 fichiers)
        callees.rs                           228
        carry.rs                             307
        collect.rs                           195
        counter.rs                           158
        ctx.rs                               278
        driver.rs                            217
        env.rs                               158
        eval.rs                              447
        eval_pure.rs                          63
        held_range.rs                        122
        interp.rs                            440
        jumps.rs                             109
        loop_guard.rs                         94
        mod.rs                                50
        narrow.rs                            182
        place.rs                             122
        remainder.rs                          80
        try_catch.rs                          76
        window.rs                             37
        window_tests.rs                      353  [test]
        sealed_tables/                       800  (7 fichiers)
          declared.rs                        256
          inductive.rs                        71
          mod.rs                              32
          ranges.rs                           63
          tests.rs                           835  [test]
          unbound.rs                          23
          uses.rs                            355
      relational/                          14540  (95 fichiers)
        methods.rs                            69
        mod.rs                               107
        run.rs                               268
        test_support.rs                      310  [test]
        trace.rs                             319  [test]
        container/                          1536  (7 fichiers)
          field_write.rs                     132
          grow.rs                            303
          grow_precondition.rs               365
          mod.rs                              19
          positivity.rs                      268
          positivity_discharge.rs            254
          positivity_local.rs                195
        dataflow/                           1983  (10 fichiers)
          call_site_verdicts.rs              121
          flow.rs                            445
          guarded_steps.rs                    86
          merge.rs                            65
          mod.rs                              19
          nonneg.rs                          376
          read_solved.rs                     328
          units.rs                           235
          width_stamp.rs                     124
          nonneg/                            184  (1 fichiers)
            def_scan.rs                      184
        domain/                             1038  (8 fichiers)
          decompose.rs                        27
          field_classes.rs                    89
          mod.rs                              13
          terms.rs                           353
          ty_facts.rs                         53
          decompose/                         503  (3 fichiers)
            conditions.rs                    130
            extremum.rs                       54
            operands.rs                      319
        fault/                              1768  (16 fichiers)
          fault_summary.rs                   148
          mod.rs                              12
          fault_lower/                      1236  (10 fichiers)
            guard.rs                         145
            kill.rs                          207
            lower.rs                         246
            mod.rs                            57
            recognise.rs                     270
            route.rs                         209
            run.rs                            43
            splice.rs                         59
            test_support.rs                   23  [test]
            write.rs                        1096  [test]
          interproc_fault/                   372  (4 fichiers)
            call_site.rs                     146
            entry.rs                         131
            mod.rs                            43
            receiver.rs                       52
        graph/                              3042  (18 fichiers)
          cfg.rs                             281
          cfg_types.rs                       283
          extract.rs                         335
          field_barrier.rs                   268
          mod.rs                              18
          parking_callees.rs                  64
          record.rs                          177
          seed.rs                            131
          cfg/                              1485  (10 fichiers)
            access_fact.rs                    55
            assign_facts.rs                  188
            expr.rs                          280
            extremum.rs                      167
            queries.rs                       134
            shape.rs                         112
            stmt.rs                          428
            tests.rs                         542  [test]
            window_scan.rs                    82  [test]
            wire.rs                          121
        interproc/                          3038  (16 fichiers)
          accessor_stamp.rs                  102
          interface.rs                       145
          mod.rs                              18
          sealed_callees.rs                  278
          size_ctx.rs                        367
          whole_program.rs                    53
          size_effect/                       782  (3 fichiers)
            derive.rs                        335
            mod.rs                           316
            tracked.rs                       131
          whole_program/                    1293  (7 fichiers)
            assumed.rs                        90
            candidate.rs                     125
            fixpoint.rs                      224
            keys.rs                          184
            propose.rs                       329
            sites.rs                         195
            unit.rs                          146
        invariant/                          1691  (15 fichiers)
          class_derivation.rs                168
          class_invariant.rs                  74
          consume.rs                         155
          edge_fields.rs                      60
          external_write.rs                   89
          field_mutation.rs                   67
          invariant.rs                       169
          invariant_solve.rs                 269
          invariant_solve_tests.rs            59
          literal_writes.rs                  192
          mod.rs                              38
          place_inv.rs                        28
          static_lengths.rs                   49
          template_instances.rs               78
          verify.rs                          196
    dispatch/                                786  (10 fichiers)
      atomic_lowering.rs                      32
      inline_decision.rs                     227
      intrinsic_lowering.rs                   52
      mod.rs                                  17
      site_constructor.rs                     97
      subclass_closure.rs                    151
      template_body.rs                        80
      trait_box_synth.rs                      38
      trait_dispatch_rows.rs                  41
      trait_impl_closure.rs                   51
    effects/                                2984  (23 fichiers)
      arena_usage.rs                          47
      call_effects.rs                        376
      call_effects_tables.rs                  69
      callee_writes.rs                        79
      cold_fn.rs                             226
      error_numbering.rs                      33
      failure_record.rs                       79
      hash_key_usage.rs                       94
      may_throw.rs                           336
      mod.rs                                  23
      nofree.rs                              248
      purity.rs                              362
      tail_call.rs                           145
      tail_expr.rs                            72
      call_effects/                           82  (1 fichiers)
        caches.rs                             82
      failure_record/                          0  (1 fichiers)
        tests.rs                             166  [test]
      termination/                           713  (7 fichiers)
        call_edges.rs                         61
        compute.rs                           144
        counted_for.rs                        98
        loop_class.rs                         81
        mod.rs                                53
        tests.rs                             852  [test]
        walker.rs                            276
    layout/                                 1983  (13 fichiers)
      access_align.rs                        282
      access_bytes.rs                        225
      field_receiver.rs                       66
      mod.rs                                  14
      rtti_layout.rs                         243
      field_inline/                          837  (5 fichiers)
        fold.rs                              108
        gate.rs                              210
        mod.rs                                83
        run.rs                                55
        scan.rs                              381
      field_layout/                          316  (3 fichiers)
        mod.rs                                44
        rank.rs                              131
        slots.rs                             141
    length/                                 1114  (10 fichiers)
      len_source.rs                          339
      mod.rs                                  10
      field_len/                             765  (7 fichiers)
        candidates.rs                        107
        constructors.rs                      187
        count.rs                              82
        mod.rs                                71
        scan.rs                              221
        stamp.rs                              97
        tests.rs                             578  [test]
      len_source/                              0  (1 fichiers)
        tests.rs                             487  [test]
    loops/                                  4454  (33 fichiers)
      loop_shape.rs                          106
      mod.rs                                  18
      short_trip.rs                          221
      trip_count.rs                          204
      unpredictable_branch.rs                 72
      loop_bounds_hoist/                    2593  (15 fichiers)
        base.rs                              192
        bound_invariance.rs                   86
        exactness.rs                         101
        groups.rs                            373
        keys.rs                              164
        mod.rs                                68
        nest.rs                              418
        run.rs                               202
        scan.rs                              243
        sites.rs                             230
        stable_callees.rs                    113
        unconditional.rs                     222
        verdict.rs                            87
        writes.rs                             94
        exactness/                             0  (1 fichiers)
          tests.rs                           165  [test]
      loop_unroll/                          1240  (12 fichiers)
        annotator.rs                          86
        boost_cost.rs                         75
        boost_cost_tests.rs                  125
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
    memory/                                 6653  (48 fichiers)
      abandoned_release.rs                    90
      address_taken.rs                       205
      array_count_check_downgrade.rs         129
      ctor_init.rs                           201
      join_release.rs                         55
      launch_result.rs                        46
      mod.rs                                  29
      monitor_exclusion.rs                   130
      returns_owned_string.rs                266
      shared_weak_usage.rs                    92
      string_accumulator.rs                  244
      thread_result_release.rs               119
      zero_init.rs                           100
      alloc_routing/                         526  (7 fichiers)
        fill_tier.rs                          26
        frontend_tests.rs                    249  [test]
        mod.rs                                27
        release_plan.rs                      195  [test]
        router.rs                            180
        strategy.rs                          293
        tests.rs                             550  [test]
      array_count_check_downgrade/             0  (1 fichiers)
        tests.rs                             200  [test]
      ffi_string_ownership/                 1484  (7 fichiers)
        candidates.rs                         95
        disqualify.rs                        384
        facts.rs                             286
        mod.rs                                58
        run.rs                                48
        array_elems/                         613  (2 fichiers)
          disqualify.rs                      408
          mod.rs                             205
      launch_result/                         933  (5 fichiers)
        awaited.rs                           339
        future_fields.rs                     176
        proofs.rs                            345
        release.rs                            73
        tests.rs                             159  [test]
      loop_arena_scope/                     1010  (9 fichiers)
        checker.rs                           269
        lending_tests.rs                     512  [test]
        mod.rs                                98
        origin.rs                            358
        run.rs                                52
        scopes.rs                            161
        tests.rs                             696  [test]
        verdict.rs                            72
        verdict_tests.rs                     211  [test]
      thread_locality/                       994  (6 fichiers)
        cause.rs                              88
        field_types.rs                       169
        mod.rs                                60
        run.rs                                42
        seed.rs                              363
        stamp.rs                             272
    shared/                                 2904  (17 fichiers)
      call_graph.rs                           70
      callee_lists.rs                         80
      div_facts.rs                           173
      enumerated_calls.rs                    263
      inline_expansion.rs                    142
      mod.rs                                  20
      mul_induction.rs                       269
      nonneg_facts.rs                        195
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
  hir_builder/                             55450  (322 fichiers)
    api.rs                                   429
    declaration_visitor.rs                   119
    mod.rs                                    58
    module_key.rs                             46
    rebound.rs                               121
    scope.rs                                 189
    annotation/                              654  (7 fichiers)
      binding.rs                              40
      members.rs                              85
      mod.rs                                  64
      report.rs                              113
      resolve.rs                              81
      site.rs                                 97
      vocabulary.rs                          174
    bounds/                                 1116  (6 fichiers)
      infer.rs                                90
      infer_tests.rs                         375
      mod.rs                                 217
      propagate.rs                           170
      scope.rs                               264
      tests.rs                               306  [test]
    ctx/                                    1918  (12 fichiers)
      callable.rs                            111
      crate_ctx.rs                            91
      diagnostics.rs                         111
      function_ctx.rs                        153
      generics.rs                            206
      lower_ctx.rs                           418
      mod.rs                                  29
      options.rs                             244
      scope_doors.rs                         128
      snapshot.rs                            166
      synthesis_guards.rs                    119
      type_declarations.rs                   142
    expr/                                  21857  (135 fichiers)
      layout_query.rs                        158
      mod.rs                                 401
      tests.rs                               324  [test]
      thin_fn.rs                             185
      access_grp/                           1019  (7 fichiers)
        access.rs                            424
        builtin_property_lowering.rs          88
        lvalue.rs                            276
        mod.rs                                17
        pointer_ops.rs                       117
        range_access.rs                       49
        value_write.rs                        48
      assignment/                            981  (6 fichiers)
        bounded_slot.rs                       78
        classify.rs                           47
        compound.rs                          329
        mod.rs                               228
        narrowing.rs                          93
        rmw.rs                               206
      binary/                               1542  (11 fichiers)
        arith.rs                             249
        bit.rs                                98
        bit_tests.rs                         316
        bit_vector.rs                        120
        cmp.rs                               191
        dispatch.rs                          144
        logic.rs                              42
        mod.rs                               103
        range.rs                              81
        shift_count.rs                        92
        structural.rs                        106
      coerce/                               2185  (12 fichiers)
        cast_classify.rs                     236
        const_int.rs                          86
        fn_ptr_cast.rs                        63
        into_slot.rs                         386
        mod.rs                                25
        slot_fit.rs                           86
        string_concat.rs                     226
        struct_value.rs                       51
        type_ops.rs                          284
        type_ops_tests.rs                    451
        unary.rs                             159
        window_store.rs                      132
      ctrl/                                 2176  (10 fichiers)
        catch_expr.rs                        222
        lambda.rs                            306
        lambda_capture.rs                    226
        match_type.rs                        143
        mod.rs                               114
        match_expr/                         1165  (5 fichiers)
          exhaustive.rs                      255
          mod.rs                             318
          pattern_lower.rs                   443
          pattern_variant.rs                 149
          tests.rs                           851  [test]
      dispatch/                             7114  (56 fichiers)
        concurrency.rs                       156
        mod.rs                                 6
        calls/                              6952  (54 fichiers)
          called_method.rs                    19
          method.rs                          438
          mod.rs                              50
          thread_call.rs                      87
          args/                             1000  (6 fichiers)
            arg_slots.rs                     154
            mod.rs                            23
            named_args.rs                    155
            resolution.rs                    200
            return_ty.rs                     141
            signature.rs                     327
          intrinsics/                       2796  (23 fichiers)
            async_call.rs                    102
            checked_narrow.rs                153
            integer_intents.rs               105
            mod.rs                            26
            primitives.rs                    172
            shared_call.rs                   156
            task_methods.rs                   90
            unchecked_index.rs               207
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
          method/                            732  (7 fichiers)
            declared_call.rs                  38
            finish.rs                        163
            safe_method.rs                    47
            safe_nav.rs                      149
            shared_receiver.rs                85
            static_call.rs                   215
            struct_receiver.rs                35
          path/                              717  (4 fichiers)
            enum_ctor.rs                     146
            free_function.rs                 337
            mod.rs                            12
            scoped_call.rs                   222
          tests/                             731  (4 fichiers)  [test]
            function_calls.rs                 45
            handle_verbs.rs                  135
            method_dispatch.rs               527
            mod.rs                            24
          traits/                           1113  (6 fichiers)
            mod.rs                            14
            trait_dispatch.rs                184
            trait_fallback.rs                202
            trait_qualified.rs               102
            trait_box/                       611  (2 fichiers)
              mod.rs                         292
              synth.rs                       319
      leaves/                                739  (5 fichiers)
        identifier.rs                        204
        literals.rs                          169
        mod.rs                                 8
        scoped_path.rs                       301
        self_expr.rs                          57
      mem/                                  4943  (21 fichiers)
        allocation.rs                        306
        allocation_tests.rs                  255
        array_buf_binding.rs                 188
        array_concat.rs                      338
        array_repeat.rs                      274
        collections.rs                       355
        collections_tests.rs                 571
        ctor_check.rs                        338
        mod.rs                                19
        ownership_verbs.rs                    67
        shared_array.rs                      108
        struct_literal.rs                    405
        value_gestures/                     1719  (9 fichiers)
          array_copy.rs                      291
          contract.rs                        251
          copy_shape.rs                      204
          copy_source.rs                     146
          duplicate.rs                       160
          functions.rs                       237
          grants.rs                          299
          lower.rs                           104
          mod.rs                              27
      primitive_members/                     414  (3 fichiers)
        convert.rs                           293
        mod.rs                               121
        tests.rs                             132  [test]
    function/                               1510  (10 fichiers)
      builder.rs                             382
      declared.rs                             78
      field_defaults.rs                      147
      implicit_super.rs                       71
      lower_param.rs                          79
      mod.rs                                 304
      receiver.rs                            178
      throws.rs                               21
      trait_methods.rs                       201
      upsert_role.rs                          49
    int_eval/                                198  (2 fichiers)
      limits.rs                               27
      mod.rs                                 171
    narrowing/                               434  (5 fichiers)
      mod.rs                                  25
      null_propagate.rs                      108
      null_scope.rs                          118
      type_propagate.rs                       88
      type_scope.rs                           95
    passes/                                 4944  (27 fichiers)
      annotation_check.rs                     77
      annotation_check_tests.rs              320
      class_statics.rs                        65
      declared_bindings.rs                    87
      field_layouts.rs                       130
      folded_const.rs                        114
      global_const_eval.rs                   317
      global_const_eval_tests.rs             542
      global_const_fold.rs                   308
      global_const_literals.rs               156
      global_const_operands.rs                87
      global_constants.rs                    169
      impl_index.rs                           77
      inheritance_check.rs                   164
      inheritance_clause.rs                   85
      link_libs.rs                            27
      lower_decls.rs                         438
      method_tables.rs                        49
      mod.rs                                 243
      native_symbol_collision.rs              77
      preregister_ids.rs                     301
      preregister_reserve.rs                 169
      preregister_signatures.rs              344
      register_refusals.rs                   115
      target_filter.rs                       280
      use_tree.rs                            129
      xcrate.rs                               74
    pipeline/                               1391  (8 fichiers)
      checks_schedule.rs                     355
      clean_program.rs                       323
      exports.rs                             248
      front.rs                               133
      mod.rs                                  16
      orchestrate.rs                         178
      support.rs                              49
      whole_order.rs                          89
    stdlib_class/                           8385  (40 fichiers)
      abstract_instances.rs                   85
      body_remap.rs                          161
      ctor_shape.rs                          150
      definition.rs                          103
      free_function.rs                       223
      generic_template.rs                    341
      handle_verdict.rs                      156
      mod.rs                                 180
      native_fn.rs                           191
      register.rs                            379
      register_dtor.rs                        69
      register_methods.rs                    112
      synthesize.rs                          406
      synthesize_const.rs                     72
      synthesize_struct.rs                   130
      synthesize_tests.rs                    467
      synthesize_trait.rs                    206
      type_ref.rs                            198
      instantiate/                          4756  (22 fichiers)
        args.rs                              156
        body_subst.rs                        108
        bounds.rs                            439
        build.rs                             376
        element_ownership.rs                 380
        element_reclaim.rs                   432
        free_fn.rs                           202
        match_type_fold.rs                   135
        method_clone.rs                      326
        mint.rs                              163
        mod.rs                               324
        queries.rs                            82
        rebinding.rs                         174
        respecialise.rs                       64
        slot_ownership.rs                    138
        subst.rs                             229
        table_rebuild.rs                      84
        tests.rs                             124  [test]
        when_materialise.rs                  118
        fuse_entries/                        826  (3 fichiers)
          mod.rs                             255
          rewrite.rs                         395
          verify.rs                          176
    stmt/                                   3041  (19 fichiers)
      block.rs                               156
      defer.rs                                16
      destructure.rs                         167
      drop_statement.rs                       31
      exceptions.rs                          283
      if_stmt.rs                              68
      loops.rs                               376
      mod.rs                                 183
      nested.rs                               70
      release_slot.rs                        136
      return_stmt.rs                          40
      super_call.rs                          186
      synchronized.rs                         94
      var_decl.rs                            311
      loops/                                 924  (5 fichiers)
        for_of_array.rs                      205
        for_of_iteration.rs                  278
        for_of_protocol.rs                   151
        for_of_range_value.rs                194
        synthetic.rs                          96
    synth_dtor/                             2927  (13 fichiers)
      enum_teardown.rs                       265
      enum_teardown_tests.rs                 258
      explicit_tail.rs                       260
      field_cleanup.rs                       434
      field_payloads.rs                       34
      mod.rs                                 191
      owned_string_fields.rs                 349
      plan.rs                                269
      shared_slots.rs                        144
      stamp.rs                               152
      teardown_set.rs                        186
      teardown_set_tests.rs                  385
      tests.rs                               873  [test]
    synthesis/                               548  (2 fichiers)
      mod.rs                                 274
      referenced_types.rs                    274
    tables/                                  848  (4 fichiers)
      exports.rs                             167
      mod.rs                                  30
      names.rs                               366
      signatures.rs                          285
    type_def/                               3632  (19 fichiers)
      alias.rs                                21
      class.rs                               272
      class_inherit.rs                       231
      class_methods.rs                       285
      enum_.rs                               258
      field_default.rs                       244
      layout.rs                               77
      layout_decl.rs                          71
      mod.rs                                 141
      struct_.rs                             134
      supertypes.rs                           77
      trait_def.rs                           145
      trait_default.rs                       228
      trait_default_carry.rs                 315
      trait_default_metadata.rs              209
      trait_default_value.rs                 264
      trait_impl.rs                          343
      trait_source.rs                        163
      when_methods.rs                        154
    types/                                   901  (6 fichiers)
      bounded_window.rs                      181
      mod.rs                                 245
      named_refs.rs                           69
      names.rs                                58
      resolve_ctx.rs                         348
      tests.rs                               297  [test]
    visibility/                              184  (1 fichiers)
      mod.rs                                 184
  hir_checks/                              13919  (94 fichiers)
    allocation_count.rs                       94
    harness.rs                                28
    impl_target_shape.rs                      48
    impl_unsupported_call.rs                 131
    main_present.rs                           63
    mod.rs                                    56
    unsupported_features.rs                  150
    zero_init_owner.rs                        91
    concurrency/                            1786  (12 fichiers)
      async_check.rs                          95
      closure_capture.rs                     205
      double_await.rs                         27
      handle_origins.rs                      373
      mod.rs                                  15
      type_reach.rs                          136
      async_check/                           935  (5 fichiers)
        async_callee_name.rs                  53
        async_cleanup.rs                      95
        async_rules.rs                       425
        lent_launch.rs                       362
        tests.rs                            1147  [test]
      double_await/                            0  (1 fichiers)
        tests.rs                             938  [test]
    ctor_field_init/                         411  (5 fichiers)
      facts.rs                               141
      fields.rs                               81
      mod.rs                                  48
      no_constructor.rs                       53
      rules.rs                                88
    exceptions/                              589  (4 fichiers)
      exception_check.rs                     375
      mod.rs                                  11
      type_circuit.rs                         87
      exception_check/                       116  (1 fichiers)
        throwable_operands.rs                116
    ffi/                                     419  (4 fichiers)
      bounded_foreign.rs                      37
      catalogued_import.rs                   149
      extern_layout.rs                       222
      mod.rs                                  11
    flow/                                   1072  (9 fichiers)
      assignment_flow.rs                     424
      bare_return.rs                          32
      bool_condition.rs                       95
      break_continue.rs                      114
      mod.rs                                  45
      reachable_return.rs                     35
      assignment_flow/                        80  (1 fichiers)
        loops.rs                              80
      definite_assignment/                   247  (2 fichiers)
        collect.rs                           144
        mod.rs                               103
    ownership/                              6815  (33 fichiers)
      borrow_escape.rs                       331
      closeable_check.rs                     230
      launch_borrow.rs                       174
      loop_size.rs                            51
      mod.rs                                  49
      mut_struct.rs                          167
      mutate.rs                              196
      place_aliases.rs                       409
      projection.rs                           40
      receiver_move.rs                       243
      receiver_mut.rs                        226
      closeable_check/                      1009  (5 fichiers)
        flow.rs                              297
        release.rs                           217
        resource.rs                          183
        flow/                                312  (2 fichiers)
          expressions.rs                     163
          loops.rs                           149
      flow/                                 3690  (17 fichiers)
        binders.rs                           215
        binding_state.rs                     214
        dependents.rs                        218
        diagnostics.rs                       217
        element_views.rs                     121
        explicit_drops.rs                     56
        field_aliases.rs                     163
        field_chain.rs                        85
        mod.rs                               169
        state.rs                             282
        tracker.rs                           287
        transfers.rs                         406
        transition_right.rs                  207
        walk/                               1050  (4 fichiers)
          branches.rs                        201
          expr.rs                            367
          mod.rs                             127
          stmt.rs                            355
    traits/                                 1141  (9 fichiers)
      edge_arity.rs                          132
      mod.rs                                  22
      trait_binding.rs                       111
      trait_conformance.rs                   345
      trait_field_gate.rs                     93
      trait_handle_dispatch.rs               126
      trait_qualified_members.rs             136
      trait_redeclared_methods.rs             87
      value_trait_use.rs                      89
    types/                                  1025  (10 fichiers)
      aggregate_equality.rs                  167
      carried_element_ops.rs                 289
      enum_payload.rs                         47
      mod.rs                                  23
      nullable_repr.rs                       154
      print_args.rs                           64
      range_check.rs                          85
      return_type.rs                          96
      shared_value_type.rs                    58
      window_contract.rs                      42
  hir_passes/                              60176  (363 fichiers)
    mod.rs                                    61
    pipeline.rs                              278
    temp_local.rs                            137
    transform.rs                             253
    write_effects.rs                         241
    branch_outline/                          735  (5 fichiers)
      extract.rs                             248
      mod.rs                                  32
      pass.rs                                 58
      region.rs                              397
      tests.rs                               556  [test]
    concurrency/                            3015  (12 fichiers)
      mod.rs                                   4
      async_lowering/                       3011  (11 fichiers)
        departure_hoist.rs                   269
        extract.rs                           100
        flag_classes.rs                      349
        frame.rs                             194
        frame_release.rs                     307
        mod.rs                               377
        normalize.rs                         271
        release_nulling.rs                   428
        rewrite.rs                           233
        segments/                            483  (2 fichiers)
          dispatch.rs                         94
          mod.rs                             389
    dispatch/                               2954  (17 fichiers)
      bound_dispatch.rs                      251
      mod.rs                                  12
      shared_trait_call.rs                   301
      shared_trait_destroy.rs                242
      sole_class_bodies.rs                   101
      value_type_bodies.rs                    58
      ctor_inline/                           490  (2 fichiers)
        mod.rs                               419
        substitute.rs                         71
      factory_inline/                        773  (4 fichiers)
        mod.rs                               120
        shape.rs                             421
        site.rs                              232
        tests.rs                             816  [test]
      inline_trivial/                        418  (2 fichiers)
        mod.rs                               365
        substitute.rs                         53
      param_passing/                         308  (3 fichiers)
        lend.rs                              155
        mod.rs                                33
        stamp.rs                             120
    idioms/                                 3996  (19 fichiers)
      mod.rs                                   7
      array_idioms/                         1589  (7 fichiers)
        alias.rs                             253
        array_move.rs                        184
        calloc_elision.rs                    169
        fission.rs                           178
        for_loop.rs                          122
        mod.rs                               296
        recognise.rs                         387
      realloc_idiom/                         991  (4 fichiers)
        mod.rs                               194
        places.rs                            419
        recognise.rs                         378
        tests.rs                            1646  [test]
      upsert_idiom/                         1409  (7 fichiers)
        inert.rs                             155
        mod.rs                               318
        recognise.rs                         240
        roles.rs                             201
        shape.rs                             170
        slot_preserving.rs                   325
        tests.rs                            1192  [test]
    loops/                                  5565  (26 fichiers)
      for_of_range_end.rs                    283
      for_of_range_end_tests.rs              585
      mod.rs                                  10
      auto_vectorize/                       1847  (8 fichiers)
        bounds.rs                            197
        emit.rs                              408
        legality.rs                          126
        mod.rs                               418
        node.rs                              103
        reduce.rs                            437
        refusal.rs                            78
        walk.rs                               80
      gather_prefetch/                       669  (3 fichiers)
        mod.rs                               322
        recognise.rs                         347
        tests.rs                            1022  [test]
      licm/                                  971  (4 fichiers)
        first_iteration.rs                    84
        invariance.rs                        412
        load_hoist.rs                         48
        mod.rs                               427
      monotonic_break/                       458  (3 fichiers)
        mod.rs                               170
        pattern.rs                           224
        rewrite.rs                            64
      self_tail_call/                        742  (5 fichiers)
        eligibility.rs                       101
        journal.rs                            67
        mod.rs                                73
        rewrite.rs                           280
        transform.rs                         221
    memory/                                37327  (243 fichiers)
      alias_pair_journal.rs                   86
      arg_owner.rs                           129
      exception_message.rs                   323
      materialize_temps.rs                   334
      mod.rs                                  28
      own_arg_temps.rs                       318
      param_rc_convention.rs                 373
      payload_binder_move.rs                 430
      ptr_offset.rs                          259
      rebound_shared_params.rs               143
      refcount_balance.rs                    445
      result_alias.rs                        136
      retention.rs                            58
      drop_insertion/                      26046  (160 fichiers)
        awaited_tests.rs                     234  [test]
        driver.rs                            154
        exit_paths_tests.rs                  932  [test]
        exit_scene.rs                        293  [test]
        mod.rs                               100
        test_support.rs                      215  [test]
        tests.rs                            2046  [test]
        bindings/                           7520  (38 fichiers)
          borrow_alias.rs                     86
          call_moves.rs                      263
          caller_owned_params.rs             188
          classify.rs                        156
          departing.rs                       436
          departure_doors.rs                 348
          departure_kinds.rs                 165
          door_marks.rs                      138
          door_tally.rs                       92
          drop_flags.rs                      418
          explicit_free.rs                   299
          flag_in_place.rs                   174
          flag_statements.rs                 166
          flagged_stores.rs                  161
          fresh_storage.rs                   144
          hand_release.rs                    328
          mod.rs                              37
          moved_out.rs                       268
          net_zero_alias.rs                   69
          own_param_binding.rs               281
          own_params.rs                      427
          owner_set.rs                        60
          parked_locals.rs                   289
          reclaimable_ty.rs                  104
          result_names.rs                    116
          sole_use_temps.rs                  179
          split_store.rs                     372
          surrendered_scrutinees.rs           66
          transferred.rs                      90
          value_positions.rs                 445
          flag_candidates/                   937  (7 fichiers)
            early_exits.rs                    77
            joins.rs                          90
            mod.rs                            62
            parted.rs                        223
            scan.rs                          449
            tests.rs                         341  [test]
            scan/                             36  (1 fichiers)
              exits.rs                        36
          moved_out/                         218  (1 fichiers)
            walk.rs                          218
        decision/                            805  (6 fichiers)
          facts.rs                           178
          heap_site.rs                       155
          mod.rs                              57
          sites.rs                           226
          store_sites.rs                      77
          table.rs                           112
        elements/                           3335  (21 fichiers)
          appearance_modes.rs                 50
          array_aliases.rs                    97
          binding_life.rs                    172
          deferred_buffer.rs                  89
          elem_disqualifier.rs               420
          elem_ownership.rs                  404
          element_reclaim.rs                 348
          fresh_arrays.rs                     95
          mod.rs                              33
          owned_array_producers.rs           170
          param_elements.rs                   72
          reclaim_lends.rs                    78
          reclaim_proof.rs                   435
          slot_shapes.rs                     118
          taken_element.rs                   108
          unique_array_params.rs             366
          unrowed_kinds.rs                   128
          elem_disqualifier/                 152  (3 fichiers)
            stores.rs                         92
            tests.rs                         189  [test]
            through_slot.rs                   60
          unique_array_params/                 0  (1 fichiers)
            tests.rs                         116  [test]
        fields/                             1974  (18 fichiers)
          accessor_views.rs                  272
          array_view_tests.rs                121  [test]
          decline.rs                          35  [test]
          disqualifier.rs                    390
          enum_view_tests.rs                 141  [test]
          field_plan.rs                     1742  [test]
          field_store.rs                     298
          field_writers.rs                   333
          mod.rs                              30
          own_param_moves.rs                  56
          snapshot.rs                         61
          store_order_tests.rs               119  [test]
          store_rule.rs                      184  [test]
          taken_field.rs                     260
          taken_field_tests.rs               217  [test]
          whole_values.rs                    219  [test]
          written_fields.rs                  274
          written_fields_tests.rs            261  [test]
        handles/                             560  (3 fichiers)
          abandoned.rs                       345
          mod.rs                               9
          stores.rs                          206
        ledger/                             1816  (12 fichiers)
          acquisition.rs                     222
          mod.rs                              15
          rearm.rs                           120
          release.rs                         409
          release_audit.rs                   181
          release_order.rs                   204
          scope.rs                           130
          withheld.rs                        120
          release/                           415  (4 fichiers)
            inherited.rs                      55
            lookup.rs                        131
            plan.rs                          126
            vocab.rs                         103
        program/                            2397  (14 fichiers)
          callee_returns.rs                  251
          closure_env.rs                     146
          collectors.rs                      155
          enum_teardown_check.rs             149
          fresh_locals.rs                    173
          join_ownership.rs                   40
          mod.rs                              20
          owned_object.rs                    104
          path_verdict.rs                    213
          program_facts.rs                   358
          program_facts_tests.rs             279
          program_tables.rs                  147
          returns_fresh.rs                   324
          unwind_owners.rs                    38
        reclaim/                            2762  (16 fichiers)
          alias_handoff.rs                    94
          aliasing.rs                        133
          flow_escapes.rs                    127
          joined_displaced.rs                 75
          local_cfg.rs                       371
          local_flow.rs                      248
          local_reclaim.rs                   229
          mod.rs                              24
          reassign.rs                        163
          reclaim_scan.rs                    264
          shared_reclaim.rs                  158
          store_generation.rs                281
          store_rebind.rs                    212
          store_transfer.rs                  167
          string_reclaim.rs                  185
          value_reads.rs                      31
        unwind/                              336  (4 fichiers)
          mod.rs                              10
          unwind_reach.rs                    185
          unwind_stamp.rs                     46
          unwind_withheld.rs                  95
        walk/                               4287  (21 fichiers)
          block_tail.rs                      378
          branch_owner.rs                    139
          carried_fields.rs                  345
          carried_fields_tests.rs            232  [test]
          decl.rs                            427  [test]
          element_store.rs                   237
          emit_dec.rs                        316
          exit_retention.rs                  292
          exit_value.rs                      181
          first_store.rs                     146
          for_function.rs                    277
          inline_elements.rs                  85
          mod.rs                              27
          return_exit.rs                     148
          rewrite.rs                         194
          site_decision.rs                   285
          stmt.rs                            320
          terminates.rs                       32
          throw_exit.rs                       73
          walker.rs                          363
          walker_ops.rs                      449
      escape/                               5409  (42 fichiers)
        conditional_tests.rs                 239  [test]
        escaping_allocations.rs               50  [test]
        frame_confinement.rs                 233
        kept_aggregate_tests.rs              105  [test]
        mod.rs                               232
        origin.rs                            510  [test]
        overwritten_fields.rs                125
        owned_arena.rs                        52
        owned_graph.rs                       269
        owned_stack.rs                       124
        owned_util.rs                         92
        parked_receiver_tests.rs             153  [test]
        promoter.rs                          162  [test]
        result_tables.rs                      78
        seal.rs                              166
        stamp.rs                              65
        struct_literal_tests.rs               62  [test]
        tests.rs                            1992  [test]
        arena/                              1137  (8 fichiers)
          mod.rs                              98
          promote.rs                         219
          frame_escape/                      820  (6 fichiers)
            assign.rs                         56
            collect.rs                       123
            mod.rs                            46
            route.rs                          86
            visit.rs                         239
            walker.rs                        270
        collector/                           966  (4 fichiers)
          entry.rs                           119
          mod.rs                             252
          reassign.rs                        289
          walk.rs                            306
        handover/                           1870  (12 fichiers)
          appearances.rs                     310
          binding.rs                          72
          entry.rs                           173
          fate.rs                            226
          last_use.rs                        253
          mod.rs                              41
          stamp.rs                           117
          tests.rs                           706  [test]
          joined_tasks/                      678  (4 fichiers)
            flow.rs                          220
            launches.rs                      234
            mod.rs                           224
            tests.rs                         375  [test]
      object_sharing/                        481  (6 fichiers)
        families.rs                           68
        mod.rs                                51
        places.rs                             88
        source.rs                             69
        stamp.rs                              75
        walk.rs                              130
      own_arg_temps/                         330  (1 fichiers)
        operands.rs                          330
      rebound_shared_params/                   0  (1 fichiers)
        tests.rs                             306  [test]
      refcount_balance/                       81  (1 fichiers)
        branch_arms.rs                        81
      slot_class/                            146  (2 fichiers)
        mod.rs                                95
        mutation_visitor.rs                   51
      string_acquire/                        722  (8 fichiers)
        container.rs                          37
        driver.rs                             45
        exception.rs                         155
        mod.rs                                44
        owned_arrays.rs                      181
        rewriter.rs                          260
        tests.rs                             368  [test]
        views.rs                             112  [test]
      unzeroed_alloc/                       1050  (9 fichiers)
        local_uses.rs                        192
        mod.rs                                67
        nest.rs                              218
        quiet_callees.rs                      58
        scan.rs                              130
        single_loop.rs                       137
        store.rs                              92
        target.rs                            156
        tests.rs                            1640  [test]
    nullability/                             883  (9 fichiers)
      body_reading.rs                        189
      local_nullability.rs                   112
      mod.rs                                  12
      param_nullability.rs                   175
      param_nullability_tests.rs             256
      param_slots.rs                          68
      safe_field_narrow.rs                    71
      test_support.rs                         84  [test]
      value_needs.rs                         316  [test]
    numeric/                                2638  (15 fichiers)
      abs_idiom.rs                           300
      const_fold.rs                          395
      mod.rs                                  11
      peephole.rs                            414
      return_widening.rs                     136
      strength_reduce.rs                     396
      mersenne_modulo/                       385  (5 fichiers)
        dividend.rs                           60
        divisor.rs                            98
        fold.rs                              119
        mod.rs                               108
        tests.rs                             372  [test]
      peephole/                              601  (4 fichiers)
        bool_literal.rs                       86
        narrow.rs                            297
        three_way.rs                         136
        vector.rs                             82
    reach/                                   510  (4 fichiers)
      mod.rs                                  99
      reached.rs                             209
      references.rs                           74
      type_edges.rs                          128
    redundancy/                              956  (5 fichiers)
      dce.rs                                 163
      mod.rs                                   5
      cse/                                   788  (3 fichiers)
        key.rs                               293
        mod.rs                               364
        writes.rs                            131
    transforms_schedule/                     627  (3 fichiers)
      mod.rs                                 199
      post_check.rs                          232
      pre_check.rs                           196
  pass/                                      292  (4 fichiers)
    facts.rs                                 100
    mod.rs                                    40
    report.rs                                 34
    watch.rs                                 118
  pretty/                                   1749  (8 fichiers)
    mod.rs                                   183
    hir_dump/                               1566  (7 fichiers)
      decisions.rs                           102
      expr.rs                                346
      forms.rs                               244
      loops.rs                                90
      mod.rs                                 327
      ops.rs                                  45
      stmt.rs                                412
  tests/                                   21697  (85 fichiers)  [test]
    accessor_coalesce.rs                     288
    arena_placement.rs                       288
    arena_spliced_children.rs                239
    array_literal_element_width.rs           325
    async_argument_release.rs                184
    async_handle_move.rs                      88
    auto_vectorize_const_global_bound.rs      98
    bound_locals.rs                           66
    bounded_divisor.rs                       299
    bounds_hoist_adversarial.rs              703
    call_grants.rs                           345
    cast_range.rs                             62
    departing_release.rs                      90
    drop_clears_the_field.rs                  58
    drop_places.rs                           156
    drop_refusals.rs                          66
    enum_payload_coercion.rs                  95
    enumerated_calls.rs                      103
    error_cases.rs                           398
    escape_stamp.rs                          158
    extern_layout.rs                         157
    field_inline.rs                          355
    for_of_iteration.rs                      425
    generic_application.rs                   539
    global_const_folding.rs                  306
    guard_narrowing.rs                        76
    invariants.rs                            689
    local_generation.rs                      208
    local_nullability.rs                     402
    loop_hoist_displaced.rs                  434
    loop_hoist_purity.rs                     417
    match_scrutinee_release.rs                86
    method_return_summary.rs                 379
    mod.rs                                   294
    nesting_limits.rs                        111
    never_returning_call.rs                  191
    nullable_owner_release.rs                116
    nullable_return_lift.rs                  109
    object_sharing.rs                        306
    ownership_soundness_refusals.rs          546
    ownership_verbs.rs                       201
    param_alias_release.rs                   368
    param_passing.rs                         180
    pipeline_gating.rs                        64
    reach.rs                                 267
    reach_dependencies.rs                    205
    relational_array_param_len.rs            154
    relational_class_invariant_stamp.rs      313
    relational_constructor_solves.rs         160
    relational_consume.rs                    358
    relational_interproc.rs                  197
    relational_invariant.rs                  569
    relational_unsat_state.rs                 94
    relational_whole_program.rs              276
    relational_write_shape.rs                310
    release_pairing.rs                       545
    release_shapes_soundness.rs              191
    same_frame_try_release.rs                133
    sealed_callees.rs                        111
    short_trip_loops.rs                      110
    site_constructor.rs                      117
    slot_widening.rs                         184
    stdlib_factory_release.rs                 55
    store_consume.rs                         327
    store_verdicts.rs                        104
    strict_errors.rs                         167
    string_concat_fresh.rs                    55
    super_call_self_attrs.rs                  87
    tail_release_order.rs                    191
    tier_decisions_arrays.rs                 462
    tier_decisions_objects.rs                508
    tier_probe.rs                            297
    unsafe_block_scope.rs                     47
    value_gestures.rs                        353
    workspace.rs                             774
    workspace_traits.rs                      351
    core/                                   2557  (9 fichiers)
      control_flow.rs                        224
      declarations.rs                        673
      error_cases.rs                         286
      imports.rs                             249
      mod.rs                                  25
      operators.rs                           155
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
  call/                                     2533  (12 fichiers)
    edge.rs                                  107
    from_hir.rs                              426
    mod.rs                                    27
    param_index.rs                           170
    resolve.rs                               318
    sites.rs                                 119
    trait_rows.rs                            132
    writes.rs                                285
    writes_tests.rs                          513
    suspending/                              436  (3 fichiers)
      derive.rs                              102
      mod.rs                                 271
      seed.rs                                 63
  cfg/                                       930  (4 fichiers)
    descent.rs                               389
    loop_parts.rs                            110
    mod.rs                                    18
    unwind.rs                                413
  int/                                       544  (5 fichiers)
    bounded_slots.rs                         134
    const_eval.rs                            135
    mod.rs                                    42
    transfers.rs                             190
    ty_range.rs                               43
  loops/                                     951  (5 fichiers)
    canon.rs                                 263
    counted.rs                               395
    cursor.rs                                262
    mod.rs                                    31
    tests.rs                                 340  [test]
  ownership/                                4954  (26 fichiers)
    clean_move_ins.rs                        327
    clean_move_ins_tests.rs                  120
    escape.rs                                104
    index_only.rs                            273
    literal_block.rs                         100
    mod.rs                                    57
    rc.rs                                    409
    reclaim.rs                               402
    released_elsewhere.rs                    252
    retention.rs                             396
    strings.rs                               117
    param/                                  1843  (10 fichiers)
      keep.rs                                207
      mod.rs                                  26
      receiver.rs                            134
      store_away.rs                          443
      capture/                               797  (2 fichiers)
        mod.rs                               397
        walk.rs                              400
      store_away/                            236  (4 fichiers)
        forward.rs                            78
        launch.rs                             50
        payload_transfer.rs                   40
        target.rs                             68
    retention/                               554  (5 fichiers)
      aliases.rs                             131
      kept.rs                                286
      stored_types.rs                         73
      testing.rs                              64
      aliases/                                 0  (1 fichiers)
        tests.rs                             189  [test]
  place/                                    1342  (9 fichiers)
    addr_taken.rs                            126
    counts.rs                                117
    escape.rs                                262
    index.rs                                 127
    mod.rs                                    62
    receiver.rs                               74
    result_sources.rs                        317
    storage_names.rs                         257
    counts/                                    0  (1 fichiers)
      tests.rs                               184  [test]
```

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Cross-phase order: `alloc_routing` after `unzeroed_alloc`, `trip_count` after `auto_vectorize`, `realloc_idiom` after `drop_insertion` | Stated in row comments only; not `provides` / `requires` edges | Declared `requires` / `provides` on the rows in `hir_analyses/schedule.rs` and `hir_passes/transforms_schedule/` so the kernel `Pipeline` validates them |
| Four schedules as four `Pipeline`s | Order across tables is checked by `whole_order`, not by one schedule | A single cross-table `Pipeline` in `axle_sema_kernel::pass` |
| Hand-placed steps (stages 0–4, 6–9, 11–13, 16) | Ordered by statements in Rust bodies, outside the kernel driver; not in the observer | Rows in a schedule table; `check_pass_is_scheduled.sh` rejects new ones until then |
| `class_invariants` bit | Raised by hand in its pass body; no schedule row | A row with `flips = class_invariants` in the analyses table |
