# Sema — module inventory and the pipeline as executed

A factual inventory of the sema crates — `axle_sema`, `axle_sema_lowering`,
`axle_sema_passes`, `axle_sema_core` — and of `axle_sema_facts` and `axle_sema_decisions`: every module, its size, and the stage of the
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
  to 14 540 lines and 95 files (`relational`), and a row's
  internal order is described by no table.

## What the pass families do not hold

The foundation the pass families stand on is a **separate crate**,
[`axle_sema_facts`](/crates/2-sema/axle_sema_facts/README.md): what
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

Sizes are in the [full tree](#full-tree), which is generated and gated by
[`axle_doccheck`](/crates/7-dev/axle_doccheck/README.md): every number
there is **production lines** — a file's total minus every `#[cfg(test)]`
module, with a file its parent declares under `#[cfg(test)] mod …` listed whole
and marked `[test]`. The table below says which crate holds each directory and
what it is for.

| Directory | Crate | Role |
|---|---|---|
| `hir_analyses/` | `axle_sema_passes` | Derive-and-stamp passes. Supplies the 73-row analyses table. |
| `hir_passes/` | `axle_sema_passes` | HIR-rewriting passes. Supplies the two transform tables, the ten transform rows of the check table, one row of the analyses table, and hand-placed steps. |
| `hir_checks/` | `axle_sema_passes` | Diagnostic-only walkers. Supplies 30 rows of the check table and the 3 late trait checks. |
| `pass/` | `axle_sema_passes` | The Axle half of the kernel's pass driver: the invalidation domain (`facts`), the schedule's diagnostic sink (`report`), the ran/changed observer (`watch`). Read by all three schedule tables, owned by none. |
| `pipeline/` | `axle_sema_passes` | `ProgramRun`, the blocking-check schedule and the whole-pipeline order check: the door the driver enters the passes through. |
| `hir_builder/` | `axle_sema_lowering` | AST → HIR lowering, id tables, stdlib synthesis, generic instantiation. Private, behind the `lowering` door. |
| `lowering/` | `axle_sema_lowering` | `Lowering` and `Lowered`, the per-crate loop, the export record. |
| `error/` | `axle_sema_core` | `SemanticError`, `ErrorCode`, the `msg::*` factories (CONV-008). |
| `assignability/` | `axle_sema_core` | The assignability relation, shared by lowering and the checks. |
| `api.rs`, `driver/` | `axle_sema` | The public entry points and `SemaPipeline`. |
| `crates/2-sema/axle_sema/tests/pipeline/` | `axle_sema` | The source-driven tests of the whole pipeline, one integration binary over the public API. |
| `tests/` (crate root) | `axle_sema` | `invariants.rs`, `samples.rs`, `generics.rs`, `node_id_uniqueness.rs`, `transform_independence.rs`, the agreement suites, `support/`. |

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
| 422 | `crates/2-sema/axle_sema_core/src/error/code.rs` |
| 590 | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/collections.rs` |
| 574 | `crates/0-base/axle_hir/src/pretty/hir_dump/expr.rs` |
| 450 | `crates/2-sema/axle_sema_passes/src/hir_passes/loops/licm/invariance.rs` |
| 447 | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/elements/elem_ownership.rs` |
| 437 | `crates/2-sema/axle_sema_passes/src/hir_passes/loops/auto_vectorize/emit.rs` |
| 401 | `crates/2-sema/axle_sema_passes/src/hir_checks/exceptions/exception_check.rs` |

Two of these are allowlisted organic (`hir_dump/expr.rs`,
`collections.rs`); the rest sit
under the cap, and the list exists to keep them there.

## The pipeline as executed

The stages, in the order `SemaPipeline::run_recovering` runs them. The
**Ordered by** column is what decides the position of the steps inside a stage: a
kernel `Pipeline` validates its rows' edges and tiers in every build profile, and
`whole_order` re-reads the four tables as one sequence for the rules that are
global; *hand* means the position is a statement in a Rust function body, checked
by nothing but `check_pass_is_scheduled.sh`, which rejects a new one.

| # | Stage | Steps | Ordered by | Timed |
|---:|---|---:|---|:-:|
| 0 | `lower_all_crates` — prelude/import synthesis, name registration, body lowering | per-crate loop | hand (`lowering/per_crate.rs`) | ✅ `register-names` |
| 1 | `freeze` — id tables frozen, node-id watermark published | 1 | hand | ✅ |
| 5 | pre-check transforms, opened by the five rows that settle what the program is made of (`site_constructor`, `synth_destructors`, `bound_dispatch`, `object_sharing`, `crate_symbols`, the last for a workspace only) and closed by the five `string` hand-over rows (`returns_owned_string`, `upsert_idiom`, `string_acquire`, `returns_owned_string_after_acquire`, `materialize_temps`) | 22 | `Pipeline` (`pre_check::pre_check_schedule`) | ✅ per row |
| 10b | `reach::drop_unjudged` (only for a binary of several crates): stamps and strips the dependency bodies neither the entry nor the built crate reaches | 1 | hand | ✅ |
| 11 | blocking checks + interleaved transforms, closed by the `ffi_string_ownership` stamp | 42 | `Pipeline` (`checks_schedule`) | ✅ per row |
| 13 | `string_array_release::run` | 1 | hand | ❌ |
| 13b | `reach::drop_unemittable`: a carried library body codegen cannot lower becomes a declaration | 1 | hand | ❌ |
| 14 | `async_lowering::run` (only when the build emits code, `LoweringOptions::emits_code`; off on the LSP path) | 1 | hand | ❌ |
| 14b | `reach::run` (only for a binary, `UnreachedBodies::Dropped`): stamps and strips the functions the entry cannot reach | 1 | hand | ✅ |
| 15 | post-check transforms | 17 | `Pipeline` (`post_check::post_check_schedule`) | ✅ per row |
| 16 | analyses | 73 | `Pipeline` (`hir_analyses::schedule`) | ✅ per row |
| 17 | `assert_invariants` (debug builds only), then `value_trait_use` + `trait_field_gate` (only when the entry point is required and not a stdlib module), then `trait_handle_dispatch` (always) | 4 | hand | ❌ |

Stages 13, 14 and 17 do not appear in `axle build --verbose`. They hold seven
steps with no timing row: three in stages 13–14 and four in stage 17.

### Stage 11 — blocking checks

The table holds **42 rows**; the count in the heading above is kept only so the
heading's anchor stays put. 30 diagnostic-only checks (`main_present` among
them, gated), 11 HIR-rewriting transforms, interleaved, and one closing stamp:

```
⟂window_proof · window_contract
⟂payload_binder_move
ownership · ⟂own_arg_temps · ⟂rebound_shared_params · ⟂param_rc_convention · ⟂local_nullability
⟂refcount_balance · ⟂shared_trait_call · ⟂drop_insertion · ⟂shared_trait_destroy
exception_check · flow · ctor_field_init · return_type
⟂return_widening · range_check · double_await · async_check · closeable_check
closure_capture · trait_edge_arity · trait_conformance · trait_qualified_members · trait_redeclared_methods
impl_target_shape
impl_unsupported_call · type_circuit · enum_payload · nullable_repr · shared_value_type
extern_layout · catalogued_import · bounded_foreign · unsupported_features · aggregate_equality
carried_element_ops · print_args · allocation_count
main_present(gated)
ffi_string_ownership(stamp)
```

`⟂` marks a rewriting transform. `drop_insertion` both rewrites and pushes
errors. `main_present` gates on the entry point (required, and not a stdlib
module); the two shared-dispatch transforms gate on `!is_stdlib_module`.

### Stage 16 — analyses

The table holds **73 rows**; the count in the heading above is kept only so the
heading's anchor stays put.

```
error_numbering · may_throw · tail_call · call_effects · purity · termination
cold_fn · arena_usage · nofree · ctor_init · zero_init · loop_shape
alloc_routing · loop_arena_scope · trip_count · loop_unroll · len_source
field_len · index_signedness · scalar_signedness · range · bounds_dom
bounds_redundancy · template_body · realloc_idiom · callee_writes · relational
accessor_shape · fault_lower · accessor_coalesce · narrowing_roundtrip
may_throw_post_fault · tail_call_post_fault · call_effects_post_fault
positive_range · loop_invariant_divisor · main_signature · tail_expr
param_abi_attrs · param_ref_attrs · load_abi_attrs · inline_decision
subclass_closure · trait_dispatch_rows · thread_locality · trait_box_synth
trait_impl_closure · rtti_layout · field_inline · field_layout
shared_weak_usage · callee_writes_final · loop_bounds_hoist
intrinsic_lowering · atomic_lowering · join_release · thread_result_release
abandoned_release · address_taken · call_convention · failure_record
return_pointer_claim · window_claims · nonneg_params · short_trip
unpredictable_branch · array_count_check_downgrade · assume_utility
mersenne_modulo · access_bytes · field_receiver · monitor_exclusion
hash_key_usage
```

Seven rows rewrite the HIR rather than only stamping it — `realloc_idiom` (whose
body lives in `hir_passes`), `fault_lower`, `accessor_coalesce`,
`narrowing_roundtrip`, `trait_box_synth`, `field_inline` and `mersenne_modulo` —
and are built from `RewritePass` so they declare what they destroy, each for a
reason written at its row. The other sixty-six are a `StampPass`, whose set is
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
2. **The blocking-check table** — the 30 `hir_checks` rows.
3. **From a rewriting transform** — `drop_insertion` and `async_lowering` both
   push `SemanticError`s.
4. **After the analyses** — `value_trait_use` (E0605), `trait_field_gate`
   (E0709), which need `trait_dispatch_rows`.

A malformed pass table is itself reported as a diagnostic
(`SemanticError::pass_schedule_invalid`, via `axle_sema_passes::pass::report`)
rather than run out of order — per table at construction, and once per process
across all four (`pipeline::whole_order`).

## Kernel mechanism

`axle_sema_kernel::pass` offers one driver, `pass::Pipeline`, and all four tables
ride it: declared order, `requires` / `provides` / `forbids` validation, the two
`PassTier` rules, gating on the context *and the sink so far*, per-row timing,
`on_ran`, a `PassObserver`, and driver-applied invalidation.

**Invalidation** is live, over one fact. `Inv` is
`axle_sema_passes::pass::facts::FactSet`, and `SemaFact::DropPlan` carries what has actually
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
kernel: it is a false report on a correct pipeline. `axle_sema_passes/src/pass/facts.rs` states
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
one sequence — `pipeline::whole_order` concatenates the four tables'
`OrderSpec`s once per process, which is the scope at which the two tier rules
mean anything.

The tier is claimed only by the twenty-two transforms (`Transform::tier`), where two
differential guards hold it to its word. Of the 73 analyses rows, the 46 mandatory
ones declare `Lower`; the 27 wrapped in `optional(…)` declare `Optimise` and are
held to that claim by the same two guards.

## Observability

Two tiers, per [`analyses/decision-journal.md`](analyses/decision-journal.md):

- **`Profiler`** (`axle build --verbose`) — one row per scheduled pass plus the
  hand-placed steps that carry a `timed(...)` call. The steps of stages 13, 13b, 14
  and 17 carry none.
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

`OptLevel` is defined in `crates/3-codegen/axle_codegen_lowering/src/opt_level.rs`; the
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

The analyses honour the floor too: 27 of the 73 rows carry `optional(…)` and are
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

Generated, and gated: [`axle_doccheck`](/crates/7-dev/axle_doccheck/README.md)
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
  api.rs                                     442
  lib.rs                                      73
  driver/                                    133  (2 files)
    mod.rs                                     7
    orchestrate.rs                           126
```

### `axle_sema_lowering` — the elaboration

The one crate of semantic analysis that reads the AST: it returns a typed,
resolved HIR, and has no edge to the passes that run on it. Its door is on its
[README](/crates/2-sema/axle_sema_lowering/README.md).

```
src/
  lib.rs                                      30
  tests.rs                                     4  [test]
  hir_builder/                             50514  (298 files)
    declaration_visitor.rs                   119
    mod.rs                                    44
    module_key.rs                             46
    rebound.rs                               121
    scope.rs                                 190
    annotation/                              656  (7 files)
      binding.rs                              40
      members.rs                              85
      mod.rs                                  64
      report.rs                              113
      resolve.rs                              81
      site.rs                                 97
      vocabulary.rs                          176
    bounds/                                 1124  (6 files)
      infer.rs                                91
      infer_tests.rs                         380
      mod.rs                                 218
      propagate.rs                           170
      scope.rs                               265
      tests.rs                               309  [test]
    ctx/                                    1791  (12 files)
      callable.rs                            112
      crate_ctx.rs                            91
      diagnostics.rs                         125
      function_ctx.rs                        155
      generics.rs                            207
      lower_ctx.rs                           421
      mod.rs                                  28
      options.rs                              95
      scope_doors.rs                         128
      snapshot.rs                            167
      synthesis_guards.rs                    119
      type_declarations.rs                   143
    expr/                                  21794  (135 files)
      layout_query.rs                        159
      mod.rs                                 403
      tests.rs                               325  [test]
      thin_fn.rs                             190
      access_grp/                           1027  (7 files)
        access.rs                            426
        builtin_property_lowering.rs          89
        lvalue.rs                            279
        mod.rs                                17
        pointer_ops.rs                       118
        range_access.rs                       50
        value_write.rs                        48
      assignment/                            994  (6 files)
        bounded_slot.rs                       79
        classify.rs                           47
        compound.rs                          329
        mod.rs                               236
        narrowing.rs                          94
        rmw.rs                               209
      binary/                               1560  (11 files)
        arith.rs                             248
        bit.rs                               100
        bit_tests.rs                         318
        bit_vector.rs                        123
        cmp.rs                               193
        dispatch.rs                          146
        logic.rs                              44
        mod.rs                               104
        range.rs                              83
        shift_count.rs                        95
        structural.rs                        106
      coerce/                               2090  (12 files)
        cast_classify.rs                     132
        const_int.rs                          87
        fn_ptr_cast.rs                        65
        into_slot.rs                         386
        mod.rs                                20
        slot_fit.rs                           87
        string_concat.rs                     228
        struct_value.rs                       52
        type_ops.rs                          282
        type_ops_tests.rs                    456
        unary.rs                             162
        window_store.rs                      133
      ctrl/                                 2184  (10 files)
        catch_expr.rs                        224
        lambda.rs                            309
        lambda_capture.rs                    226
        match_type.rs                        139
        mod.rs                               114
        match_expr/                         1172  (5 files)
          exhaustive.rs                      258
          mod.rs                             318
          pattern_lower.rs                   445
          pattern_variant.rs                 151
          tests.rs                           843  [test]
      dispatch/                             7051  (56 files)
        concurrency.rs                       159
        mod.rs                                 6
        calls/                              6886  (54 files)
          called_method.rs                    19
          method.rs                          438
          mod.rs                              47
          thread_call.rs                      91
          args/                              865  (6 files)
            arg_slots.rs                     156
            mod.rs                            23
            named_args.rs                    155
            resolution.rs                    202
            return_ty.rs                      86
            signature.rs                     243
          intrinsics/                       2823  (23 files)
            async_call.rs                    104
            checked_narrow.rs                154
            integer_intents.rs               108
            mod.rs                            26
            primitives.rs                    174
            shared_call.rs                   157
            task_methods.rs                   91
            unchecked_index.rs               206
            weak_call.rs                      28
            word_access.rs                   168
            vector_builtins/                1607  (13 files)
              blend.rs                        71
              convert.rs                     155
              helpers.rs                     119
              instance.rs                    229
              lane.rs                        120
              lanewise.rs                    104
              mask.rs                         56
              memory.rs                      112
              mod.rs                         145
              shape.rs                       188
              shuffle.rs                      92
              splat.rs                       102
              type_receiver.rs               114
          method/                            745  (7 files)
            declared_call.rs                  39
            finish.rs                        166
            safe_method.rs                    48
            safe_nav.rs                      152
            shared_receiver.rs                86
            static_call.rs                   218
            struct_receiver.rs                36
          path/                              722  (4 files)
            enum_ctor.rs                     147
            free_function.rs                 340
            mod.rs                            12
            scoped_call.rs                   223
          tests/                             741  (4 files)  [test]
            function_calls.rs                 45
            handle_verbs.rs                  140
            method_dispatch.rs               532
            mod.rs                            24
          traits/                           1136  (6 files)
            mod.rs                            14
            trait_dispatch.rs                186
            trait_fallback.rs                204
            trait_qualified.rs               104
            trait_box/                       628  (2 files)
              mod.rs                         293
              synth.rs                       335
      leaves/                                749  (5 files)
        identifier.rs                        203
        literals.rs                          170
        mod.rs                                 8
        scoped_path.rs                       310
        self_expr.rs                          58
      mem/                                  4971  (21 files)
        allocation.rs                        307
        allocation_tests.rs                  257
        array_buf_binding.rs                 190
        array_concat.rs                      340
        array_repeat.rs                      274
        collections.rs                       355
        collections_tests.rs                 573
        ctor_check.rs                        342
        mod.rs                                19
        ownership_verbs.rs                    67
        shared_array.rs                      107
        struct_literal.rs                    407
        value_gestures/                     1733  (9 files)
          array_copy.rs                      298
          contract.rs                        249
          copy_shape.rs                      206
          copy_source.rs                     146
          duplicate.rs                       164
          functions.rs                       238
          grants.rs                          300
          lower.rs                           105
          mod.rs                              27
      primitive_members/                     416  (3 files)
        convert.rs                           293
        mod.rs                               123
        tests.rs                             134  [test]
    function/                               1523  (10 files)
      builder.rs                             383
      declared.rs                             78
      field_defaults.rs                      147
      implicit_super.rs                       71
      lower_param.rs                          81
      mod.rs                                 307
      receiver.rs                            182
      throws.rs                               21
      trait_methods.rs                       204
      upsert_role.rs                          49
    narrowing/                               438  (5 files)
      mod.rs                                  25
      null_propagate.rs                      109
      null_scope.rs                          119
      type_propagate.rs                       89
      type_scope.rs                           96
    pre_passes/                             4964  (27 files)
      annotation_check.rs                     77
      annotation_check_tests.rs              320
      class_statics.rs                        66
      declared_bindings.rs                    86
      field_layouts.rs                       130
      folded_const.rs                        115
      global_const_eval.rs                   317
      global_const_eval_tests.rs             542
      global_const_fold.rs                   309
      global_const_literals.rs               157
      global_const_operands.rs                88
      global_constants.rs                    169
      impl_index.rs                           77
      inheritance_check.rs                   164
      inheritance_clause.rs                   86
      link_libs.rs                            27
      lower_decls.rs                         441
      method_tables.rs                        49
      mod.rs                                 243
      native_symbol_collision.rs              77
      preregister_ids.rs                     304
      preregister_reserve.rs                 171
      preregister_signatures.rs              351
      register_refusals.rs                   115
      target_filter.rs                       280
      use_tree.rs                            129
      xcrate.rs                               74
    stdlib_class/                           8449  (40 files)
      abstract_instances.rs                   85
      body_remap.rs                          160
      ctor_shape.rs                          152
      definition.rs                          105
      free_function.rs                       228
      generic_template.rs                    342
      handle_verdict.rs                      156
      mod.rs                                 179
      native_fn.rs                           197
      register.rs                            384
      register_dtor.rs                        70
      register_methods.rs                    113
      synthesize.rs                          410
      synthesize_const.rs                     73
      synthesize_struct.rs                   131
      synthesize_tests.rs                    467
      synthesize_trait.rs                    208
      type_ref.rs                            199
      instantiate/                          4790  (22 files)
        args.rs                              158
        body_subst.rs                        108
        bounds.rs                            442
        build.rs                             379
        element_ownership.rs                 381
        element_reclaim.rs                   434
        free_fn.rs                           204
        match_type_fold.rs                   136
        method_clone.rs                      328
        mint.rs                              167
        mod.rs                               324
        queries.rs                            85
        rebinding.rs                         176
        respecialise.rs                       65
        slot_ownership.rs                    141
        subst.rs                             231
        table_rebuild.rs                      84
        tests.rs                             125  [test]
        when_materialise.rs                  119
        fuse_entries/                        828  (3 files)
          mod.rs                             259
          rewrite.rs                         397
          verify.rs                          172
    stmt/                                   3057  (19 files)
      block.rs                               157
      defer.rs                                16
      destructure.rs                         167
      drop_statement.rs                       32
      exceptions.rs                          284
      if_stmt.rs                              68
      loops.rs                               372
      mod.rs                                 183
      nested.rs                               71
      release_slot.rs                        136
      return_stmt.rs                          41
      super_call.rs                          186
      synchronized.rs                        102
      var_decl.rs                            311
      loops/                                 931  (5 files)
        for_of_array.rs                      206
        for_of_iteration.rs                  279
        for_of_protocol.rs                   153
        for_of_range_value.rs                196
        synthetic.rs                          97
    synthesis/                               548  (2 files)
      mod.rs                                 274
      referenced_types.rs                    274
    tables/                                  851  (4 files)
      exports.rs                             168
      mod.rs                                  30
      names.rs                               367
      signatures.rs                          286
    type_def/                               3710  (19 files)
      alias.rs                                21
      class.rs                               273
      class_inherit.rs                       232
      class_methods.rs                       286
      enum_.rs                               260
      field_default.rs                       244
      layout.rs                               77
      layout_decl.rs                          72
      mod.rs                                 142
      struct_.rs                             135
      supertypes.rs                           77
      trait_def.rs                           169
      trait_default.rs                       230
      trait_default_carry.rs                 317
      trait_default_metadata.rs              228
      trait_default_value.rs                 266
      trait_impl.rs                          367
      trait_source.rs                        159
      when_methods.rs                        155
    types/                                   903  (6 files)
      bounded_window.rs                      182
      mod.rs                                 245
      named_refs.rs                           69
      names.rs                                59
      resolve_ctx.rs                         348
      tests.rs                               298  [test]
    visibility/                              186  (1 files)
      mod.rs                                 186
  lowering/                                  555  (5 files)
    crate_front.rs                            40
    exports.rs                               226
    mod.rs                                   130
    per_crate.rs                             131
    select.rs                                 28
```

### `axle_sema_passes` — the checks, the passes, the analyses

Everything done to a program once it is HIR, and the tables that order it. It
has no edge to the AST and none to the lowering.

```
src/
  lib.rs                                      30
  tests.rs                                     4  [test]
  hir_analyses/                            42678  (338 files)
    mod.rs                                   150
    schedule.rs                              411
    schedule_bounds.rs                       132
    schedule_calls.rs                         69
    schedule_row.rs                           94
    abi/                                    1364  (10 files)
      call_convention.rs                      71
      crate_symbols.rs                        46
      load_abi_attrs.rs                      230
      main_signature.rs                       19
      mod.rs                                  16
      param_abi_attrs.rs                     393
      param_ref_attrs.rs                     109
      param_ref_walk.rs                      392
      return_pointer_claim.rs                 34
      window_claims.rs                        54
    arithmetic/                             2244  (21 files)
      div_guard.rs                           173
      loop_invariant_divisor.rs              248
      mod.rs                                  16
      positive_range.rs                      118
      scalar_signedness.rs                   115
      assume_utility/                        764  (6 files)
        filter.rs                            130
        mod.rs                                56
        run.rs                                30
        tested.rs                            199
        tests.rs                             443  [test]
        verdict.rs                           349
      index_signedness/                      351  (5 files)
        mod.rs                                46
        nonneg.rs                            104
        run.rs                                35
        stamp.rs                              95
        window_seed.rs                        71
      nonneg_params/                         459  (5 files)
        call_sites.rs                        109
        mod.rs                                60
        plan.rs                              152
        tests.rs                             270  [test]
        tours.rs                             138
    bounds/                                17332  (142 files)
      bounds_dom.rs                          406
      mod.rs                                  22
      narrowing_roundtrip.rs                  62
      accessor_coalesce/                     416  (3 files)
        mod.rs                                45
        rewrite.rs                           231
        shape.rs                             140
      bounds_dom/                            361  (1 files)
        sig.rs                               361
      bounds_redundancy/                     976  (7 files)
        access.rs                            116
        miss.rs                              131
        mod.rs                                68
        run.rs                               153
        scan.rs                              376
        spine.rs                             132
        scan/                                  0  (1 files)
          tests.rs                           175  [test]
      range/                                4162  (27 files)
        callees.rs                           227
        carry.rs                             307
        collect.rs                           193
        counter.rs                           160
        ctx.rs                               277
        driver.rs                            218
        env.rs                               158
        eval.rs                              446
        eval_pure.rs                          63
        held_range.rs                        123
        interp.rs                            441
        jumps.rs                             109
        loop_guard.rs                         94
        mod.rs                                50
        narrow.rs                            184
        place.rs                             123
        remainder.rs                          81
        try_catch.rs                          76
        window.rs                             36
        window_tests.rs                      356  [test]
        sealed_tables/                       796  (7 files)
          declared.rs                        255
          inductive.rs                        71
          mod.rs                              32
          ranges.rs                           63
          tests.rs                           837  [test]
          unbound.rs                          22
          uses.rs                            353
      relational/                          10927  (101 files)
        constructor_solves_tests.rs          160  [test]
        interproc_tests.rs                   197  [test]
        invariant_tests.rs                   570  [test]
        methods.rs                            62  [test]
        mod.rs                               117
        run.rs                               269
        test_support.rs                      310  [test]
        trace.rs                             319  [test]
        whole_program_tests.rs               276  [test]
        write_shape_tests.rs                 310  [test]
        container/                          2125  (7 files)  [test]
          field_write.rs                     133
          grow.rs                            302
          grow_precondition.rs               367
          mod.rs                              19
          positivity.rs                      268
          positivity_discharge.rs            255
          positivity_local.rs                195
        dataflow/                           1993  (10 files)
          call_site_verdicts.rs              121
          flow.rs                            445
          guarded_steps.rs                    87
          merge.rs                            65
          mod.rs                              19
          nonneg.rs                          378
          read_solved.rs                     328
          units.rs                           238
          width_stamp.rs                     128
          nonneg/                            184  (1 files)
            def_scan.rs                      184
        domain/                             1045  (8 files)
          decompose.rs                        27
          field_classes.rs                    90
          mod.rs                              13
          terms.rs                           353
          ty_facts.rs                         54
          decompose/                         508  (3 files)
            conditions.rs                    132
            extremum.rs                       55
            operands.rs                      321
        fault/                              1773  (16 files)
          fault_summary.rs                   148
          mod.rs                              12
          fault_lower/                      1238  (10 files)
            guard.rs                         147
            kill.rs                          206
            lower.rs                         246
            mod.rs                            57
            recognise.rs                     271
            route.rs                         209
            run.rs                            43
            splice.rs                         59
            test_support.rs                   23  [test]
            write.rs                        1100  [test]
          interproc_fault/                   375  (4 files)
            call_site.rs                     147
            entry.rs                         132
            mod.rs                            43
            receiver.rs                       53
        graph/                              3051  (18 files)
          cfg.rs                             282
          cfg_types.rs                       283
          extract.rs                         337
          field_barrier.rs                   267
          mod.rs                              18
          parking_callees.rs                  66
          record.rs                          179
          seed.rs                            133
          cfg/                              1486  (10 files)
            access_fact.rs                    55
            assign_facts.rs                  190
            expr.rs                          279
            extremum.rs                      167
            queries.rs                       134
            shape.rs                         113
            stmt.rs                          427
            tests.rs                         546  [test]
            window_scan.rs                    83  [test]
            wire.rs                          121
        interproc/                          2679  (17 files)
          accessor_stamp.rs                  103
          interface.rs                       145
          mod.rs                              20
          sealed_callees.rs                  281
          sealed_callees_tests.rs            112  [test]
          size_ctx.rs                        395  [test]
          whole_program.rs                    53
          size_effect/                       784  (3 files)
            derive.rs                        337
            mod.rs                           317
            tracked.rs                       130
          whole_program/                    1293  (7 files)
            assumed.rs                        90
            candidate.rs                     125
            fixpoint.rs                      224
            keys.rs                          184
            propose.rs                       329
            sites.rs                         195
            unit.rs                          146
        invariant/                          2424  (15 files)  [test]
          class_derivation.rs                169
          class_invariant.rs                  75
          consume.rs                         155
          edge_fields.rs                      60
          external_write.rs                   91
          field_mutation.rs                   68
          invariant.rs                       170
          invariant_solve.rs                 269
          invariant_solve_tests.rs            59
          literal_writes.rs                  193
          mod.rs                              38
          place_inv.rs                        28
          static_lengths.rs                   51
          template_instances.rs               79
          verify.rs                          197
    dispatch/                                797  (10 files)
      atomic_lowering.rs                      33
      inline_decision.rs                     231
      intrinsic_lowering.rs                   54
      mod.rs                                  17
      site_constructor.rs                     99
      subclass_closure.rs                    152
      template_body.rs                        80
      trait_box_synth.rs                      38
      trait_dispatch_rows.rs                  41
      trait_impl_closure.rs                   52
    effects/                                2992  (23 files)
      arena_usage.rs                          47
      call_effects.rs                        378
      call_effects_tables.rs                  71
      callee_writes.rs                        80
      cold_fn.rs                             229
      error_numbering.rs                      35
      failure_record.rs                       80
      hash_key_usage.rs                       95
      may_throw.rs                           337
      mod.rs                                  23
      nofree.rs                              249
      purity.rs                              361
      tail_call.rs                           145
      tail_expr.rs                            73
      call_effects/                           74  (1 files)
        caches.rs                             74
      failure_record/                          0  (1 files)
        tests.rs                             165  [test]
      termination/                           715  (7 files)
        call_edges.rs                         63
        compute.rs                           145
        counted_for.rs                        98
        loop_class.rs                         81
        mod.rs                                53
        tests.rs                             853  [test]
        walker.rs                            275
    layout/                                 1994  (14 files)
      access_align.rs                        286
      access_bytes.rs                        224
      field_receiver.rs                       69
      mod.rs                                  14
      rtti_layout.rs                         245
      field_inline/                          835  (6 files)
        fold.rs                              107
        gate.rs                              213
        mod.rs                                85
        run.rs                                57
        scan.rs                              373
        source_tests.rs                      356  [test]
      field_layout/                          321  (3 files)
        mod.rs                                44
        rank.rs                              133
        slots.rs                             144
    length/                                 1126  (10 files)
      len_source.rs                          341
      mod.rs                                  10
      field_len/                             775  (7 files)
        candidates.rs                        110
        constructors.rs                      187
        count.rs                              83
        mod.rs                                72
        scan.rs                              223
        stamp.rs                             100
        tests.rs                             585  [test]
      len_source/                              0  (1 files)
        tests.rs                             491  [test]
    loops/                                  4493  (33 files)
      loop_shape.rs                          106
      mod.rs                                  18
      short_trip.rs                          223
      trip_count.rs                          205
      unpredictable_branch.rs                 73
      loop_bounds_hoist/                    2614  (15 files)
        base.rs                              193
        bound_invariance.rs                   86
        exactness.rs                         104
        groups.rs                            376
        keys.rs                              168
        mod.rs                                68
        nest.rs                              420
        run.rs                               201
        scan.rs                              245
        sites.rs                             229
        stable_callees.rs                    115
        unconditional.rs                     223
        verdict.rs                            90
        writes.rs                             96
        exactness/                             0  (1 files)
          tests.rs                           165  [test]
      loop_unroll/                          1254  (12 files)
        annotator.rs                          86
        boost_cost.rs                         75
        boost_cost_tests.rs                  128
        decide.rs                            112
        mod.rs                                42
        nested.rs                             80
        random_access.rs                     394
        small_unroll.rs                       24
        strided.rs                           155
        vector_main.rs                        52
        verdict.rs                           106
        decide/                                0  (1 files)
          tests.rs                           325  [test]
      short_trip/                              0  (1 files)
        tests.rs                             425  [test]
    memory/                                 6557  (52 files)
      abandoned_release.rs                    90
      address_taken.rs                       206
      array_count_check_downgrade.rs         130
      ctor_init.rs                           206
      join_release.rs                         57
      launch_result.rs                        46
      mod.rs                                  30
      monitor_exclusion.rs                   128
      returns_owned_string.rs                267
      shared_weak_usage.rs                    92
      string_accumulator.rs                  245
      thread_result_release.rs               119
      zero_init.rs                           101
      alloc_routing/                         533  (7 files)
        fill_tier.rs                          28
        frontend_tests.rs                    248  [test]
        mod.rs                                27
        release_plan.rs                      196  [test]
        router.rs                            182
        strategy.rs                          296
        tests.rs                             555  [test]
      array_count_check_downgrade/             0  (1 files)
        tests.rs                             201  [test]
      ffi_string_ownership/                  861  (5 files)
        candidates.rs                         96
        disqualify.rs                        384
        facts.rs                             289
        mod.rs                                56
        run.rs                                36
      launch_result/                         939  (5 files)
        awaited.rs                           340
        future_fields.rs                     176
        proofs.rs                            348
        release.rs                            75
        tests.rs                             162  [test]
      loop_arena_scope/                     1014  (9 files)
        checker.rs                           268
        lending_tests.rs                     512  [test]
        mod.rs                                98
        origin.rs                            360
        run.rs                                53
        scopes.rs                            162
        tests.rs                             697  [test]
        verdict.rs                            73
        verdict_tests.rs                     213  [test]
      object_sharing/                        494  (6 files)
        families.rs                           72
        mod.rs                                55
        places.rs                             90
        source.rs                             70
        stamp.rs                              76
        walk.rs                              131
      thread_locality/                       999  (6 files)
        cause.rs                              90
        field_types.rs                       171
        mod.rs                                60
        run.rs                                43
        seed.rs                              363
        stamp.rs                             272
    shared/                                 2923  (18 files)
      call_graph.rs                           71
      callee_lists.rs                         81
      div_facts.rs                           175
      enumerated_calls.rs                    264
      enumerated_calls_tests.rs              103  [test]
      inline_expansion.rs                    142
      mod.rs                                  22
      mul_induction.rs                       273
      nonneg_facts.rs                        196
      purity_compose.rs                      116
      return_summary.rs                      312
      handle_flow/                          1271  (7 files)
        flow.rs                              292
        handles.rs                            96
        mod.rs                               139
        summary.rs                            55
        walk.rs                              403
        walk/                                286  (2 files)
          alias.rs                           127
          control.rs                         159
  hir_checks/                              13848  (94 files)
    allocation_count.rs                       96
    harness.rs                                28
    impl_target_shape.rs                      53
    impl_unsupported_call.rs                 129
    main_present.rs                           64
    mod.rs                                    56
    unsupported_features.rs                  152
    zero_init_owner.rs                        91
    concurrency/                            1801  (12 files)
      async_check.rs                          95
      closure_capture.rs                     206
      double_await.rs                         27
      handle_origins.rs                      375
      mod.rs                                  15
      type_reach.rs                          138
      async_check/                           945  (5 files)
        async_callee_name.rs                  54
        async_cleanup.rs                      98
        async_rules.rs                       427
        lent_launch.rs                       366
        tests.rs                            1151  [test]
      double_await/                            0  (1 files)
        tests.rs                             940  [test]
    ctor_field_init/                         417  (5 files)
      facts.rs                               144
      fields.rs                               81
      mod.rs                                  48
      no_constructor.rs                       54
      rules.rs                                90
    exceptions/                              594  (4 files)
      exception_check.rs                     378
      mod.rs                                  11
      type_circuit.rs                         86
      exception_check/                       119  (1 files)
        throwable_operands.rs                119
    ffi/                                     422  (5 files)
      bounded_foreign.rs                      37
      catalogued_import.rs                   149
      extern_layout.rs                       223
      extern_layout_tests.rs                 158  [test]
      mod.rs                                  13
    flow/                                   1114  (9 files)
      assignment_flow.rs                     427
      bare_return.rs                          32
      bool_condition.rs                      126
      break_continue.rs                      115
      mod.rs                                  46
      reachable_return.rs                     36
      assignment_flow/                        81  (1 files)
        loops.rs                              81
      definite_assignment/                   251  (2 files)
        collect.rs                           145
        mod.rs                               106
    ownership/                              6857  (33 files)
      borrow_escape.rs                       332
      closeable_check.rs                     233
      launch_borrow.rs                       175
      loop_size.rs                            52
      mod.rs                                  50
      mut_struct.rs                          166
      mutate.rs                              198
      place_aliases.rs                       410
      projection.rs                           40
      receiver_move.rs                       244
      receiver_mut.rs                        228
      closeable_check/                      1015  (5 files)
        flow.rs                              298
        release.rs                           219
        resource.rs                          184
        flow/                                314  (2 files)
          expressions.rs                     164
          loops.rs                           150
      flow/                                 3714  (17 files)
        binders.rs                           215
        binding_state.rs                     215
        dependents.rs                        220
        diagnostics.rs                       220
        element_views.rs                     124
        explicit_drops.rs                     55
        field_aliases.rs                     164
        field_chain.rs                        86
        mod.rs                               171
        state.rs                             283
        tracker.rs                           293
        transfers.rs                         407
        transition_right.rs                  208
        walk/                               1053  (4 files)
          branches.rs                        202
          expr.rs                            368
          mod.rs                             128
          stmt.rs                            355
    traits/                                  951  (8 files)
      edge_arity.rs                          133
      mod.rs                                  21
      trait_conformance.rs                   259
      trait_field_gate.rs                     94
      trait_handle_dispatch.rs               128
      trait_qualified_members.rs             137
      trait_redeclared_methods.rs             88
      value_trait_use.rs                      91
    types/                                  1023  (10 files)
      aggregate_equality.rs                  168
      carried_element_ops.rs                 286
      enum_payload.rs                         46
      mod.rs                                  23
      nullable_repr.rs                       154
      print_args.rs                           64
      range_check.rs                          86
      return_type.rs                          97
      shared_value_type.rs                    57
      window_contract.rs                      42
  hir_passes/                              63405  (375 files)
    config.rs                                272
    mod.rs                                    62
    temp_local.rs                            139
    write_effects.rs                         241
    branch_outline/                          741  (5 files)
      extract.rs                             251
      mod.rs                                  32
      pass.rs                                 59
      region.rs                              399
      tests.rs                               557  [test]
    concurrency/                            3029  (12 files)
      mod.rs                                   4
      async_lowering/                       3025  (11 files)
        departure_hoist.rs                   270
        extract.rs                           100
        flag_classes.rs                      351
        frame.rs                             195
        frame_release.rs                     308
        mod.rs                               375
        normalize.rs                         273
        release_nulling.rs                   431
        rewrite.rs                           235
        segments/                            487  (2 files)
          dispatch.rs                         96
          mod.rs                             391
    dispatch/                               2854  (18 files)
      bound_dispatch.rs                      253
      mod.rs                                  12
      shared_trait_call.rs                   304
      shared_trait_destroy.rs                245
      sole_class_bodies.rs                   102
      value_type_bodies.rs                    59
      ctor_inline/                           492  (2 files)
        mod.rs                               421
        substitute.rs                         71
      factory_inline/                        779  (4 files)
        mod.rs                               121
        shape.rs                             424
        site.rs                              234
        tests.rs                             817  [test]
      inline_trivial/                        418  (2 files)
        mod.rs                               365
        substitute.rs                         53
      param_passing/                         190  (4 files)
        lend.rs                              155
        mod.rs                                35
        source_tests.rs                      182  [test]
        stamp.rs                             120  [test]
    idioms/                                 4013  (19 files)
      mod.rs                                   7
      array_idioms/                         1595  (7 files)
        alias.rs                             253
        array_move.rs                        185
        calloc_elision.rs                    169
        fission.rs                           177
        for_loop.rs                          124
        mod.rs                               298
        recognise.rs                         389
      realloc_idiom/                         993  (4 files)
        mod.rs                               194
        places.rs                            421
        recognise.rs                         378
        tests.rs                            1652  [test]
      upsert_idiom/                         1418  (7 files)
        inert.rs                             156
        mod.rs                               324
        recognise.rs                         241
        roles.rs                             203
        shape.rs                             170
        slot_preserving.rs                   324
        tests.rs                            1192  [test]
    loops/                                  5614  (26 files)
      for_of_range_end.rs                    286
      for_of_range_end_tests.rs              587
      mod.rs                                  10
      auto_vectorize/                       1867  (8 files)
        bounds.rs                            196
        emit.rs                              413
        legality.rs                          127
        mod.rs                               424
        node.rs                              106
        reduce.rs                            441
        refusal.rs                            78
        walk.rs                               82
      gather_prefetch/                       680  (3 files)
        mod.rs                               332
        recognise.rs                         348
        tests.rs                            1024  [test]
      licm/                                  972  (4 files)
        first_iteration.rs                    84
        invariance.rs                        413
        load_hoist.rs                         48
        mod.rs                               427
      monotonic_break/                       462  (3 files)
        mod.rs                               170
        pattern.rs                           227
        rewrite.rs                            65
      self_tail_call/                        750  (5 files)
        eligibility.rs                       102
        journal.rs                            69
        mod.rs                                73
        rewrite.rs                           281
        transform.rs                         225
    memory/                                40617  (254 files)
      alias_pair_journal.rs                   88
      arg_owner.rs                           131
      exception_message.rs                   324
      materialize_temps.rs                   335
      mod.rs                                  29
      own_arg_temps.rs                       321
      param_rc_convention.rs                 374
      payload_binder_move.rs                 433
      ptr_offset.rs                          261
      rebound_shared_params.rs               145
      refcount_balance.rs                    446
      result_alias.rs                        137
      retention.rs                            58
      drop_insertion/                      26208  (162 files)
        awaited_tests.rs                     233  [test]
        driver.rs                            155
        exit_paths_tests.rs                  934  [test]
        exit_scene.rs                        296  [test]
        mod.rs                               100
        test_support.rs                      218  [test]
        tests.rs                            2049  [test]
        bindings/                           7580  (39 files)
          borrow_alias.rs                     87
          call_moves.rs                      266
          caller_owned_params.rs             192
          classify.rs                        157
          departing.rs                       438
          departure_doors.rs                 349
          departure_kinds.rs                 167
          door_marks.rs                      138
          door_tally.rs                       92
          drop_flags.rs                      419
          explicit_free.rs                   301
          flag_in_place.rs                   173
          flag_statements.rs                 171
          flagged_stores.rs                  163
          fresh_storage.rs                   144
          hand_release.rs                    329
          mod.rs                              37
          moved_out.rs                       269
          net_zero_alias.rs                   70
          own_param_binding.rs               285
          own_params.rs                      429
          owner_set.rs                        60
          parked_locals.rs                   290
          reclaimable_ty.rs                  105
          result_names.rs                    117
          sole_use_temps.rs                  180
          split_store.rs                     372
          surrendered_scrutinees.rs           67
          transferred.rs                      91
          value_positions.rs                 448
          flag_candidates/                   956  (8 files)
            early_exits.rs                    78
            joins.rs                          91
            mod.rs                            62
            parted.rs                        225
            scan.rs                          377
            tests.rs                         342  [test]
            scan/                            123  (2 files)
              exits.rs                        36
              walk.rs                         87
          moved_out/                         218  (1 files)
            walk.rs                          218
        decision/                            811  (6 files)
          facts.rs                           179
          heap_site.rs                       156
          mod.rs                              58
          sites.rs                           228
          store_sites.rs                      78
          table.rs                           112
        elements/                           3344  (21 files)
          appearance_modes.rs                 50
          array_aliases.rs                    98
          binding_life.rs                    173
          deferred_buffer.rs                  90
          elem_disqualifier.rs               419
          elem_ownership.rs                  405
          element_reclaim.rs                 348
          fresh_arrays.rs                     97
          mod.rs                              33
          owned_array_producers.rs           171
          param_elements.rs                   73
          reclaim_lends.rs                    78
          reclaim_proof.rs                   435
          slot_shapes.rs                     120
          taken_element.rs                   108
          unique_array_params.rs             365
          unrowed_kinds.rs                   128
          elem_disqualifier/                 153  (3 files)
            stores.rs                         93
            tests.rs                         189  [test]
            through_slot.rs                   60
          unique_array_params/                 0  (1 files)
            tests.rs                         117  [test]
        fields/                             1983  (18 files)
          accessor_views.rs                  274
          array_view_tests.rs                121  [test]
          decline.rs                          35  [test]
          disqualifier.rs                    393
          enum_view_tests.rs                 141  [test]
          field_plan.rs                     1746  [test]
          field_store.rs                     299
          field_writers.rs                   332
          mod.rs                              30
          own_param_moves.rs                  57
          snapshot.rs                         60
          store_order_tests.rs               120  [test]
          store_rule.rs                      183  [test]
          taken_field.rs                     263
          taken_field_tests.rs               217  [test]
          whole_values.rs                    220  [test]
          written_fields.rs                  275
          written_fields_tests.rs            264  [test]
        handles/                             561  (3 files)
          abandoned.rs                       345
          mod.rs                               9
          stores.rs                          207
        ledger/                             1826  (12 files)
          acquisition.rs                     224
          mod.rs                              15
          rearm.rs                           121
          release.rs                         411
          release_audit.rs                   184
          release_order.rs                   204
          scope.rs                           131
          withheld.rs                        121
          release/                           415  (4 files)
            inherited.rs                      55
            lookup.rs                        131
            plan.rs                          126
            vocab.rs                         103
        program/                            2414  (14 files)
          callee_returns.rs                  252
          closure_env.rs                     147
          collectors.rs                      156
          enum_teardown_check.rs             151
          fresh_locals.rs                    173
          join_ownership.rs                   41
          mod.rs                              20
          owned_object.rs                    105
          path_verdict.rs                    213
          program_facts.rs                   360
          program_facts_tests.rs             281
          program_tables.rs                  148
          returns_fresh.rs                   326
          unwind_owners.rs                    41
        reclaim/                            2772  (16 files)
          alias_handoff.rs                    96
          aliasing.rs                        133
          flow_escapes.rs                    128
          joined_displaced.rs                 76
          local_cfg.rs                       370
          local_flow.rs                      249
          local_reclaim.rs                   231
          mod.rs                              24
          reassign.rs                        164
          reclaim_scan.rs                    263
          shared_reclaim.rs                  160
          store_generation.rs                280
          store_rebind.rs                    213
          store_transfer.rs                  166
          string_reclaim.rs                  187
          value_reads.rs                      32
        unwind/                              341  (4 files)
          mod.rs                              10
          unwind_reach.rs                    187
          unwind_stamp.rs                     48
          unwind_withheld.rs                  96
        walk/                               4321  (22 files)
          block_tail.rs                      380
          branch_owner.rs                    140
          callee_results.rs                   64
          carried_fields.rs                  348
          carried_fields_tests.rs            232  [test]
          decl.rs                            427  [test]
          element_store.rs                   241
          emit_dec.rs                        315
          exit_retention.rs                  295
          exit_value.rs                      182
          first_store.rs                     147
          for_function.rs                    277
          inline_elements.rs                  86
          mod.rs                              28
          return_exit.rs                     148
          rewrite.rs                         194
          site_decision.rs                   287
          stmt.rs                            321
          terminates.rs                       32
          throw_exit.rs                       74
          walker.rs                          365
          walker_ops.rs                      397
      escape/                               5425  (42 files)
        conditional_tests.rs                 240  [test]
        escaping_allocations.rs               52  [test]
        frame_confinement.rs                 236
        kept_aggregate_tests.rs              105  [test]
        mod.rs                               233
        origin.rs                            515  [test]
        overwritten_fields.rs                124
        owned_arena.rs                        53
        owned_graph.rs                       270
        owned_stack.rs                       125
        owned_util.rs                         94
        parked_receiver_tests.rs             153  [test]
        promoter.rs                          164  [test]
        result_tables.rs                      79
        seal.rs                              166
        stamp.rs                              67
        struct_literal_tests.rs               62  [test]
        tests.rs                            2017  [test]
        arena/                              1141  (8 files)
          mod.rs                              98
          promote.rs                         220
          frame_escape/                      823  (6 files)
            assign.rs                         56
            collect.rs                       124
            mod.rs                            46
            route.rs                          86
            visit.rs                         239
            walker.rs                        272
        collector/                           967  (4 files)
          entry.rs                           120
          mod.rs                             252
          reassign.rs                        289
          walk.rs                            306
        handover/                           1870  (12 files)
          appearances.rs                     310
          binding.rs                          71
          entry.rs                           174
          fate.rs                            226
          last_use.rs                        253
          mod.rs                              41
          stamp.rs                           118
          tests.rs                           705  [test]
          joined_tasks/                      677  (4 files)
            flow.rs                          221
            launches.rs                      233
            mod.rs                           223
            tests.rs                         376  [test]
      own_arg_temps/                         332  (1 files)
        operands.rs                          332
      rebound_shared_params/                   0  (1 files)
        tests.rs                             307  [test]
      refcount_balance/                       81  (1 files)
        branch_arms.rs                        81
      slot_class/                            150  (2 files)
        mod.rs                                98
        mutation_visitor.rs                   52
      string_acquire/                        724  (8 files)
        container.rs                          37
        driver.rs                             46
        exception.rs                         156
        mod.rs                                44
        owned_arrays.rs                      180
        rewriter.rs                          261
        tests.rs                             369  [test]
        views.rs                             112  [test]
      string_array_release/                  612  (2 files)
        disqualify.rs                        406
        mod.rs                               206
      synth_destructors/                    2949  (13 files)
        enum_teardown.rs                     266
        enum_teardown_tests.rs               263
        explicit_tail.rs                     263
        field_cleanup.rs                     440
        field_payloads.rs                     34
        mod.rs                               192
        owned_string_fields.rs               347
        plan.rs                              271
        shared_slots.rs                      144
        stamp.rs                             154
        teardown_set.rs                      189
        teardown_set_tests.rs                386
        tests.rs                             875  [test]
      unzeroed_alloc/                       1054  (9 files)
        local_uses.rs                        193
        mod.rs                                67
        nest.rs                              218
        quiet_callees.rs                      59
        scan.rs                              130
        single_loop.rs                       138
        store.rs                              93
        target.rs                            156
        tests.rs                            1645  [test]
    nullability/                             887  (9 files)
      body_reading.rs                        190
      local_nullability.rs                   111
      mod.rs                                  12
      param_nullability.rs                   176
      param_nullability_tests.rs             257
      param_slots.rs                          70
      safe_field_narrow.rs                    71
      test_support.rs                         85  [test]
      value_needs.rs                         319  [test]
    numeric/                                2652  (15 files)
      abs_idiom.rs                           302
      const_fold.rs                          398
      mod.rs                                  11
      peephole.rs                            414
      return_widening.rs                     133
      strength_reduce.rs                     399
      mersenne_modulo/                       388  (5 files)
        dividend.rs                           61
        divisor.rs                            97
        fold.rs                              121
        mod.rs                               109
        tests.rs                             373  [test]
      peephole/                              607  (4 files)
        bool_literal.rs                       88
        narrow.rs                            297
        three_way.rs                         139
        vector.rs                             83
    reach/                                   542  (5 files)
      mod.rs                                 124
      reached.rs                             210
      references.rs                           76
      tests.rs                                95  [test]
      type_edges.rs                          132
    redundancy/                              960  (5 files)
      dce.rs                                 164
      mod.rs                                   5
      cse/                                   791  (3 files)
        key.rs                               294
        mod.rs                               365
        writes.rs                            132
    transforms_schedule/                     782  (3 files)
      mod.rs                                 212
      post_check.rs                          232
      pre_check.rs                           338
  pass/                                      264  (4 files)
    facts.rs                                 100
    mod.rs                                    39
    report.rs                                 34
    watch.rs                                  91
  pipeline/                                  812  (4 files)
    checks_schedule.rs                       389
    mod.rs                                    16
    program_run.rs                           318
    whole_order.rs                            89
```

### `axle_sema_core` — the shared vocabulary

What the lowering and the passes both read. Its membership rule is on its
[README](/crates/2-sema/axle_sema_core/README.md).

```
src/
  lib.rs                                      30
  options.rs                                  88
  transform.rs                               254
  assignability/                             628  (2 files)
    mod.rs                                   322
    rules.rs                                 306
  error/                                    5142  (30 files)
    code.rs                                  491
    code_wire.rs                              62
    diag.rs                                  168
    mod.rs                                    25
    msg/                                    4396  (26 files)
      access.rs                              250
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
      ownership.rs                           370
      pattern.rs                              83
      simd.rs                                157
      target.rs                               64
      trait_binding.rs                        93
      tuple.rs                                55
      types.rs                               440
      unsupported.rs                         163
  int_eval/                                  205  (2 files)
    limits.rs                                 27
    mod.rs                                   178
```

### `axle_sema_decisions` — the decision journal

What each pass concluded at a site and what it refused. Its contents are on its
[README](/crates/2-sema/axle_sema_decisions/README.md).

```
src/
  lib.rs                                      63
  scope.rs                                   139
  test_support.rs                             40  [test]
  call/                                     2533  (14 files)
    mod.rs                                    27
    writes.rs                                286
    writes_tests.rs                          516
    graph/                                   830  (5 files)
      edge.rs                                108
      from_hir.rs                            424
      mod.rs                                   8
      param_index.rs                         170
      sites.rs                               120
    resolution/                              456  (3 files)
      mod.rs                                   5
      resolve.rs                             318
      trait_rows.rs                          133
    suspending/                              418  (3 files)
      derive.rs                              105
      mod.rs                                 272
      seed.rs                                 41
  cfg/                                       913  (4 files)
    descent.rs                               389
    loop_parts.rs                            110
    mod.rs                                    18
    unwind.rs                                396
  int/                                       544  (5 files)
    bounded_slots.rs                         135
    const_eval.rs                            135
    mod.rs                                    42
    transfers.rs                             190
    ty_range.rs                               42
  loops/                                     954  (5 files)
    canon.rs                                 265
    counted.rs                               395
    cursor.rs                                263
    mod.rs                                    31
    tests.rs                                 401  [test]
  ownership/                                4979  (28 files)
    mod.rs                                    56
    reclaim.rs                               401
    retention.rs                             394
    locals/                                  986  (5 files)
      clean_move_ins.rs                      328
      clean_move_ins_tests.rs                123
      index_only.rs                          275
      mod.rs                                   7
      released_elsewhere.rs                  253
    param/                                  1847  (10 files)
      keep.rs                                210
      mod.rs                                  26
      receiver.rs                            134
      store_away.rs                          442
      capture/                               797  (2 files)
        mod.rs                               397
        walk.rs                              400
      store_away/                            238  (4 files)
        forward.rs                            78
        launch.rs                             51
        payload_transfer.rs                   40
        target.rs                             69
    retention/                               556  (5 files)
      aliases.rs                             132
      kept.rs                                286
      stored_types.rs                         74
      testing.rs                              64
      aliases/                                 0  (1 files)
        tests.rs                             187  [test]
    values/                                  739  (5 files)
      escape.rs                              104
      literal_block.rs                       101
      mod.rs                                   8
      rc.rs                                  408
      strings.rs                             118
  place/                                    1340  (9 files)
    addr_taken.rs                            112
    counts.rs                                118
    escape.rs                                266
    index.rs                                 128
    mod.rs                                    62
    receiver.rs                               74
    result_sources.rs                        319
    storage_names.rs                         261
    counts/                                    0  (1 files)
      tests.rs                               186  [test]
```

### `axle_sema_facts` — the shared fact layer

The derivations several pass families read. Its membership rule is on its
[README](/crates/2-sema/axle_sema_facts/README.md).

```
src/
  lib.rs                                      44
  recorder.rs                                 48
  blocker/                                   595  (3 files)
    kind.rs                                  347
    mod.rs                                     6
    repair.rs                                242
  entry/                                     201  (4 files)
    decision.rs                               37
    mod.rs                                    10
    outcome.rs                                30
    subject.rs                               124
```

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Cross-phase order: `alloc_routing` after `unzeroed_alloc`, `trip_count` after `auto_vectorize`, `realloc_idiom` after `drop_insertion` | Stated in row comments only; not `provides` / `requires` edges | Declared `requires` / `provides` on the rows in `hir_analyses/schedule.rs` and `hir_passes/transforms_schedule/` so the kernel `Pipeline` validates them |
| Four schedules as four `Pipeline`s | Order across tables is checked by `whole_order`, not by one schedule | A single cross-table `Pipeline` in `axle_sema_kernel::pass` |
| Hand-placed steps (stages 0, 1, 10b, 13, 13b, 14, 14b, 17) | Ordered by statements in Rust bodies, outside the kernel driver; not in the observer | Rows in a schedule table; `check_pass_is_scheduled.sh` rejects new ones until then |
| `class_invariants` bit | Raised by hand in its pass body; no schedule row | A row with `flips = class_invariants` in the analyses table |
