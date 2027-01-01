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
| 5 | pre-check transforms, opened by the three rows that settle what each launch runs (`native_launch`, `machine_clone`, `lent_arguments`) and the six that settle what the program is made of (`site_constructor`, `synth_destructors`, `bound_dispatch`, `param_keeps`, `object_sharing`, `crate_symbols`, the last for a workspace only) and closed by the four `string` hand-over rows (`upsert_idiom`, `string_acquire`, `returns_owned_string_after_acquire`, `param_keeps_after_acquire`) | 28 | `Pipeline` (`pre_check::pre_check_schedule`) | ✅ per row |
| 10b | `reach::drop_unjudged` (only for a binary of several crates): stamps and strips the dependency bodies neither the entry nor the built crate reaches | 1 | hand | ✅ |
| 11 | blocking checks + interleaved transforms, closed by the `ffi_string_ownership` stamp | 42 | `Pipeline` (`checks_schedule`) | ✅ per row |
| 13 | `string_array_release::run` | 1 | hand | ❌ |
| 13b | `reach::drop_unemittable`: a carried library body codegen cannot lower becomes a declaration | 1 | hand | ❌ |
| 14 | `machine_lowering::run` (only when the build emits code, `HirDestination::emits_code`; off on the LSP path) | 1 | hand | ❌ |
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
⟂return_widening · range_check · double_await · launch_check · closeable_check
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
3. **From a rewriting transform** — `drop_insertion` and `machine_lowering` both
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

The tier is claimed only by the twenty-five transforms (`Transform::tier`), where two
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
  lib.rs                                      77
  driver/                                    134  (2 files)
    mod.rs                                     7
    orchestrate.rs                           127
```

### `axle_sema_lowering` — the elaboration

The one crate of semantic analysis that reads the AST: it returns a typed,
resolved HIR, and has no edge to the passes that run on it. Its door is on its
[README](/crates/2-sema/axle_sema_lowering/README.md).

```
src/
  lib.rs                                      30
  tests.rs                                     4  [test]
  hir_builder/                             51247  (304 files)
    declaration_visitor.rs                   120
    mod.rs                                    44
    module_key.rs                             46
    rebound.rs                               122
    scope.rs                                 196
    annotation/                              645  (7 files)
      binding.rs                              41
      members.rs                              85
      mod.rs                                  63
      report.rs                               99
      resolve.rs                              83
      site.rs                                 97
      vocabulary.rs                          177
    bounds/                                 1052  (6 files)
      infer.rs                                92
      infer_tests.rs                         385
      mod.rs                                 211
      propagate.rs                           138
      scope.rs                               226
      tests.rs                               321  [test]
    ctx/                                    2060  (13 files)
      callable.rs                            112
      crate_ctx.rs                            91
      diagnostics.rs                         137
      function_ctx.rs                        156
      generics.rs                            224
      known_names.rs                         227
      lower_ctx.rs                           431
      mod.rs                                  29
      options.rs                              95
      scope_doors.rs                         127
      snapshot.rs                            168
      synthesis_guards.rs                    119
      type_declarations.rs                   144
    expr/                                  22183  (139 files)
      layout_query.rs                        162
      mod.rs                                 394
      tests.rs                               328  [test]
      thin_fn.rs                             185
      access_grp/                           1129  (8 files)
        access.rs                            417
        builtin_property_lowering.rs          90
        lvalue.rs                            274
        mod.rs                                18
        pointee.rs                           106
        pointer_ops.rs                       123
        range_access.rs                       52
        value_write.rs                        49
      assignment/                            993  (6 files)
        bounded_slot.rs                       80
        classify.rs                           48
        compound.rs                          330
        mod.rs                               239
        narrowing.rs                          86
        rmw.rs                               210
      binary/                               1665  (11 files)
        arith.rs                             243
        bit.rs                               109
        bit_tests.rs                         368
        bit_vector.rs                        124
        cmp.rs                               196
        dispatch.rs                          147
        logic.rs                              45
        mod.rs                               147
        range.rs                              84
        shift_count.rs                        95
        structural.rs                        107
      coerce/                               2088  (12 files)
        cast_classify.rs                     109
        const_int.rs                          88
        fn_ptr_cast.rs                        66
        into_slot.rs                         399
        mod.rs                                20
        slot_fit.rs                           88
        string_concat.rs                     229
        struct_value.rs                       54
        type_ops.rs                          283
        type_ops_tests.rs                    441
        unary.rs                             176
        window_store.rs                      135
      ctrl/                                 2182  (10 files)
        catch_expr.rs                        229
        lambda.rs                            312
        lambda_capture.rs                    228
        match_type.rs                        140
        mod.rs                                96
        match_expr/                         1177  (5 files)
          exhaustive.rs                      267
          mod.rs                             320
          pattern_lower.rs                   443
          pattern_variant.rs                 147
          tests.rs                           854  [test]
      dispatch/                             7106  (57 files)
        concurrency.rs                       138
        mod.rs                                 6
        calls/                              6962  (55 files)
          called_method.rs                    20
          method.rs                          419
          mod.rs                              47
          thread_call.rs                      93
          args/                              854  (6 files)
            arg_slots.rs                     157
            mod.rs                            23
            named_args.rs                    155
            resolution.rs                    203
            return_ty.rs                      72
            signature.rs                     244
          intrinsics/                       2937  (24 files)
            checked_narrow.rs                153
            future_all.rs                    101
            integer_intents.rs               109
            mod.rs                            26
            primitives.rs                    175
            shared_call.rs                   158
            task_methods.rs                  111
            unchecked_index.rs               203
            weak_call.rs                      29
            word_access.rs                   165
            vector_builtins/                1707  (14 files)
              blend.rs                        72
              convert.rs                     169
              instance.rs                    249
              lane.rs                        107
              lanewise.rs                    143
              mask.rs                         57
              memory.rs                      113
              mod.rs                         143
              shuffle.rs                      93
              splat.rs                       103
              type_receiver.rs               125
              arguments/                     333  (3 files)
                helpers.rs                   125
                mod.rs                         9
                shape.rs                     199
          method/                            704  (7 files)
            declared_call.rs                  40
            finish.rs                        165
            safe_method.rs                    50
            safe_nav.rs                      144
            shared_receiver.rs                51
            static_call.rs                   216
            struct_receiver.rs                38
          path/                              722  (4 files)
            enum_ctor.rs                     138
            free_function.rs                 340
            mod.rs                            12
            scoped_call.rs                   232
          tests/                             754  (4 files)  [test]
            function_calls.rs                 45
            handle_verbs.rs                  142
            method_dispatch.rs               538
            mod.rs                            29
          traits/                           1166  (6 files)
            mod.rs                            14
            trait_dispatch.rs                189
            trait_fallback.rs                212
            trait_qualified.rs               103
            trait_box/                       648  (2 files)
              mod.rs                         295
              synth.rs                       353
      leaves/                                821  (6 files)
        identifier.rs                        191
        literals.rs                          199
        mod.rs                                 9
        null_guard.rs                         58
        scoped_path.rs                       305
        self_expr.rs                          59
      mem/                                  5040  (22 files)
        allocation.rs                        322
        allocation_tests.rs                  258
        array_buf_binding.rs                 189
        array_concat.rs                      340
        array_repeat.rs                      260
        collections.rs                       358
        collections_tests.rs                 593
        ctor_check.rs                        339
        mod.rs                                20
        ownership_verbs.rs                    68
        shared_array.rs                      109
        shared_object.rs                      61
        struct_literal.rs                    408
        value_gestures/                     1715  (9 files)
          array_copy.rs                      300
          contract.rs                        250
          copy_shape.rs                      207
          copy_source.rs                     148
          duplicate.rs                       134
          functions.rs                       241
          grants.rs                          302
          lower.rs                           106
          mod.rs                              27
      primitive_members/                     418  (3 files)
        convert.rs                           294
        mod.rs                               124
        tests.rs                             141  [test]
    function/                               1516  (10 files)
      builder.rs                             374
      declared.rs                             79
      field_defaults.rs                      148
      implicit_super.rs                       71
      lower_param.rs                          79
      mod.rs                                 305
      receiver.rs                            182
      throws.rs                               22
      trait_methods.rs                       205
      upsert_role.rs                          51
    narrowing/                               327  (5 files)
      mod.rs                                  25
      null_propagate.rs                       31
      null_scope.rs                          102
      type_propagate.rs                       82
      type_scope.rs                           87
    pre_passes/                             5062  (28 files)
      annotation_check.rs                     78
      annotation_check_tests.rs              320
      class_statics.rs                        67
      declared_bindings.rs                    88
      enum_definitions.rs                     36
      field_layouts.rs                       132
      folded_const.rs                        115
      global_const_eval.rs                   319
      global_const_eval_tests.rs             543
      global_const_fold.rs                   308
      global_const_literals.rs               158
      global_const_operands.rs                88
      global_constants.rs                    170
      impl_index.rs                           77
      inheritance_check.rs                   165
      inheritance_clause.rs                   86
      link_libs.rs                            28
      lower_decls.rs                         444
      method_tables.rs                        42
      mod.rs                                 267
      native_symbol_collision.rs              91
      preregister_ids.rs                     309
      preregister_reserve.rs                 172
      preregister_signatures.rs              360
      register_refusals.rs                   115
      target_filter.rs                       280
      use_tree.rs                            129
      xcrate.rs                               75
    stdlib_class/                           8379  (40 files)
      abstract_instances.rs                   88
      body_remap.rs                          164
      ctor_shape.rs                          153
      definition.rs                          107
      free_function.rs                       261
      generic_template.rs                    342
      handle_verdict.rs                      156
      mod.rs                                 187
      native_fn.rs                           199
      register.rs                            391
      register_dtor.rs                        72
      register_methods.rs                    114
      synthesize.rs                          410
      synthesize_const.rs                     75
      synthesize_struct.rs                   134
      synthesize_tests.rs                    468
      synthesize_trait.rs                    211
      type_ref.rs                            198
      instantiate/                          4649  (22 files)
        args.rs                              157
        body_subst.rs                        111
        bounds.rs                            309
        build.rs                             386
        element_ownership.rs                 384
        element_reclaim.rs                   429
        free_fn.rs                           208
        match_type_fold.rs                   136
        method_clone.rs                      324
        mint.rs                              168
        mod.rs                               317
        queries.rs                            81
        rebinding.rs                         189
        respecialise.rs                       67
        slot_ownership.rs                    143
        subst.rs                             205
        table_rebuild.rs                      85
        tests.rs                             125  [test]
        when_materialise.rs                  111
        fuse_entries/                        839  (3 files)
          mod.rs                             264
          rewrite.rs                         399
          verify.rs                          176
    stmt/                                   3124  (19 files)
      block.rs                               161
      defer.rs                                17
      destructure.rs                         170
      drop_statement.rs                       33
      exceptions.rs                          302
      if_stmt.rs                              70
      loops.rs                               394
      mod.rs                                 184
      nested.rs                               73
      release_slot.rs                        133
      return_stmt.rs                          42
      super_call.rs                          187
      synchronized.rs                        130
      var_decl.rs                            302
      loops/                                 926  (5 files)
        for_of_array.rs                      208
        for_of_iteration.rs                  280
        for_of_protocol.rs                   154
        for_of_range_value.rs                184
        synthetic.rs                         100
    synthesis/                               550  (2 files)
      mod.rs                                 276
      referenced_types.rs                    274
    tables/                                  911  (4 files)
      exports.rs                             169
      mod.rs                                  30
      names.rs                               415
      signatures.rs                          297
    type_def/                               3748  (19 files)
      alias.rs                                22
      class.rs                               305
      class_inherit.rs                       260
      class_methods.rs                       287
      enum_.rs                               206
      field_default.rs                       243
      layout.rs                               88
      layout_decl.rs                          73
      mod.rs                                 145
      struct_.rs                             137
      supertypes.rs                           77
      trait_def.rs                           170
      trait_default.rs                       231
      trait_default_carry.rs                 317
      trait_default_metadata.rs              232
      trait_default_value.rs                 267
      trait_impl.rs                          369
      trait_source.rs                        160
      when_methods.rs                        159
    types/                                   975  (6 files)
      bounded_window.rs                      196
      mod.rs                                 284
      named_refs.rs                           69
      names.rs                                60
      resolve_ctx.rs                         366
      tests.rs                               296  [test]
    visibility/                              187  (1 files)
      mod.rs                                 187
  lowering/                                  563  (5 files)
    crate_front.rs                            42
    exports.rs                               227
    mod.rs                                   131
    per_crate.rs                             135
    select.rs                                 28
```

### `axle_sema_passes` — the checks, the passes, the analyses

Everything done to a program once it is HIR, and the tables that order it. It
has no edge to the AST and none to the lowering.

```
src/
  lib.rs                                      30
  tests.rs                                     4  [test]
  hir_analyses/                            51903  (405 files)
    mod.rs                                   150
    schedule.rs                              416
    schedule_bounds.rs                       137
    schedule_calls.rs                         69
    schedule_row.rs                           94
    abi/                                    2425  (24 files)
      call_convention.rs                      55
      crate_symbols.rs                        47
      load_abi_attrs.rs                      270
      main_signature.rs                       19
      mod.rs                                  17
      param_ref_attrs.rs                     121
      param_ref_walk.rs                      392
      return_pointer_claim.rs                 35
      window_claims.rs                        76
      call_convention/                       139  (3 files)
        journal.rs                            65
        journal_tests.rs                     155  [test]
        verdict.rs                            74
      load_abi_attrs/                        231  (3 files)
        journal.rs                            89
        journal_tests.rs                     207  [test]
        verdict.rs                           142
      param_abi_attrs/                       525  (3 files)
        ids.rs                               105
        mod.rs                               284
        noalias_verdict.rs                   136
      param_ref_attrs/                       300  (3 files)
        journal.rs                           132
        journal_tests.rs                     279  [test]
        verdict.rs                           168
      read_only_forwarding/                  198  (3 files)
        journal.rs                            44
        mod.rs                               154
        tests.rs                             250  [test]
    arithmetic/                             2607  (24 files)
      div_guard.rs                           309
      loop_invariant_divisor.rs              344
      mod.rs                                  16
      positive_range.rs                      116
      scalar_signedness.rs                   121
      assume_utility/                        768  (6 files)
        filter.rs                            133
        mod.rs                                56
        run.rs                                30
        tested.rs                            201
        tests.rs                             443  [test]
        verdict.rs                           348
      index_signedness/                      363  (5 files)
        mod.rs                                46
        nonneg.rs                            110
        run.rs                                36
        stamp.rs                              99
        window_seed.rs                        72
      loop_invariant_divisor/                112  (3 files)
        journal.rs                            64
        journal_tests.rs                     256  [test]
        verdict.rs                            48
      nonneg_params/                         458  (5 files)
        call_sites.rs                        108
        mod.rs                                61
        plan.rs                              118
        tests.rs                             270  [test]
        tours.rs                             171
    bounds/                                22707  (153 files)
      adversarial_tests.rs                   776  [test]
      affine.rs                              112
      bounds_dom.rs                          403
      mod.rs                                  39
      narrowing_roundtrip.rs                  63
      accessor_coalesce/                     408  (3 files)
        mod.rs                                45
        rewrite.rs                           222
        shape.rs                             141
      bounds_dom/                            363  (1 files)
        sig.rs                               363
      bounds_redundancy/                     957  (7 files)
        access.rs                             94
        miss.rs                              131
        mod.rs                                68
        run.rs                               154
        scan.rs                              377
        spine.rs                             133
        scan/                                  0  (1 files)
          tests.rs                           177  [test]
      range/                                4616  (31 files)
        callees.rs                           251
        carry.rs                             316
        collect.rs                           195
        counter.rs                           162
        ctx.rs                               285
        driver.rs                            222
        edge.rs                               60
        env.rs                               179
        eval.rs                              430
        eval_pure.rs                          64
        expression_facts.rs                  155
        held_range.rs                        120
        interp.rs                            254
        jumps.rs                              89
        loop_exec.rs                         264
        loop_guard.rs                         95
        mod.rs                                54
        narrow.rs                            242
        place.rs                             124
        remainder.rs                          83
        shifted.rs                            95
        try_catch.rs                          69
        window.rs                             37
        window_tests.rs                      363  [test]
        sealed_tables/                       771  (7 files)
          declared.rs                        272
          inductive.rs                        72
          mod.rs                              33
          ranges.rs                           65
          tests.rs                           977  [test]
          unbound.rs                          29
          uses.rs                            300
      relational/                          15746  (106 files)
        constructor_solves_tests.rs          162  [test]
        interproc_tests.rs                   197  [test]
        invariant_tests.rs                   582  [test]
        methods.rs                            63
        mod.rs                               117
        run.rs                               281
        test_support.rs                      324  [test]
        trace.rs                             318
        whole_program_tests.rs               276  [test]
        write_shape_tests.rs                 310  [test]
        container/                          1571  (8 files)
          field_guard.rs                      47
          field_write.rs                     150
          grow.rs                            305
          grow_precondition.rs               353
          mod.rs                              21
          positivity.rs                      278
          positivity_discharge.rs            196
          positivity_local.rs                221
        dataflow/                           2138  (13 files)
          bridged_access.rs                   41
          call_site_verdicts.rs              121
          flow.rs                            438
          guarded_steps.rs                   105
          harvest.rs                          56
          interface_facts.rs                 105
          merge.rs                            65
          mod.rs                              25
          nonneg.rs                          374
          read_solved.rs                     264
          units.rs                           189
          width_stamp.rs                     130
          nonneg/                            225  (1 files)
            def_scan.rs                      225
        domain/                             1018  (7 files)
          decompose.rs                        27
          field_classes.rs                    90
          mod.rs                              12
          terms.rs                           385
          decompose/                         504  (3 files)
            conditions.rs                    133
            extremum.rs                       56
            operands.rs                      315
        fault/                              2122  (16 files)
          fault_summary.rs                   151
          mod.rs                              12
          fault_lower/                      1575  (10 files)
            guard.rs                         148
            kill.rs                          180
            lower.rs                         249
            mod.rs                            57
            recognise.rs                     254
            route.rs                         208
            run.rs                            43
            splice.rs                         59
            test_support.rs                   23  [test]
            write.rs                         377
          interproc_fault/                   384  (4 files)
            call_site.rs                     152
            entry.rs                         136
            mod.rs                            43
            receiver.rs                       53
        graph/                              3272  (19 files)
          cfg.rs                             285
          cfg_types.rs                       286
          extract.rs                         327
          field_barrier.rs                   237
          mod.rs                              18
          parking_callees.rs                  67
          record.rs                          258
          seed.rs                            134
          cfg/                              1660  (11 files)
            access_fact.rs                    55
            assign_facts.rs                  190
            expr.rs                          286
            extremum.rs                      167
            loops.rs                         339
            queries.rs                       134
            shape.rs                         103
            stmt.rs                          180
            tests.rs                         549  [test]
            window_scan.rs                    85
            wire.rs                          121
        interproc/                          3108  (18 files)
          accessor_stamp.rs                  104
          call_world.rs                       62
          interface.rs                       157
          mod.rs                              22
          sealed_callees.rs                  235
          sealed_callees_tests.rs            114  [test]
          size_ctx.rs                        373
          whole_program.rs                    53
          size_effect/                       790  (3 files)
            derive.rs                        337
            mod.rs                           321
            tracked.rs                       132
          whole_program/                    1312  (7 files)
            assumed.rs                        90
            candidate.rs                     125
            fixpoint.rs                      239
            keys.rs                          185
            propose.rs                       329
            sites.rs                         195
            unit.rs                          149
        invariant/                          1738  (15 files)
          class_derivation.rs                179
          class_invariant.rs                  76
          consume.rs                         155
          edge_fields.rs                      62
          external_write.rs                   94
          field_mutation.rs                   71
          invariant.rs                       173
          invariant_solve.rs                 270
          invariant_solve_tests.rs            69
          literal_writes.rs                  196
          mod.rs                              38
          place_inv.rs                        20
          static_lengths.rs                   51
          template_instances.rs               80
          verify.rs                          204
    dispatch/                                770  (10 files)
      atomic_lowering.rs                      34
      inline_decision.rs                     236
      intrinsic_lowering.rs                   55
      mod.rs                                  17
      site_constructor.rs                    101
      subclass_closure.rs                    148
      template_body.rs                        47
      trait_box_synth.rs                      38
      trait_dispatch_rows.rs                  41
      trait_impl_closure.rs                   53
    effects/                                4007  (36 files)
      arena_usage.rs                          49
      body_stamps.rs                          38
      call_effects.rs                        385
      call_effects_tables.rs                  72
      callee_writes.rs                        81
      cold_fn.rs                             266
      error_numbering.rs                      36
      failure_record.rs                       80
      hash_key_usage.rs                       77
      may_throw.rs                           369
      mod.rs                                  24
      nofree.rs                              284
      purity.rs                              346
      tail_call.rs                           239
      tail_expr.rs                            59
      call_effects/                           75  (1 files)
        caches.rs                             75
      cold_fn/                               219  (3 files)
        journal.rs                           131
        journal_tests.rs                     253  [test]
        verdict.rs                            88
      failure_record/                          0  (1 files)
        tests.rs                             168  [test]
      nofree/                                181  (3 files)
        journal.rs                           110
        journal_tests.rs                     231  [test]
        verdict.rs                            71
      purity/                                436  (4 files)
        finding.rs                           185
        journal.rs                           197
        journal_tests.rs                     335  [test]
        patterns.rs                           54
      tail_call/                             140  (3 files)
        journal.rs                            58
        journal_tests.rs                     251  [test]
        verdict.rs                            82
      termination/                           551  (6 files)
        compute.rs                           146
        counted_for.rs                        97
        loop_class.rs                         81
        mod.rs                                52
        tests.rs                             858  [test]
        walker.rs                            175
    layout/                                 1960  (14 files)
      access_align.rs                        285
      access_bytes.rs                        233
      field_receiver.rs                       68
      mod.rs                                  14
      rtti_layout.rs                         241
      field_inline/                          815  (6 files)
        fold.rs                              112
        gate.rs                              188
        mod.rs                                85
        run.rs                                59
        scan.rs                              371
        source_tests.rs                      358  [test]
      field_layout/                          304  (3 files)
        mod.rs                                44
        rank.rs                              140
        slots.rs                             120
    length/                                 1524  (14 files)
      declarations.rs                         33
      declarations_tests.rs                   55  [test]
      entry_counts.rs                        269
      len_source.rs                          357
      mod.rs                                  14
      field_len/                             851  (8 files)
        candidates.rs                        106
        constructors.rs                      188
        count.rs                              85
        local_count.rs                        72
        mod.rs                                72
        scan.rs                              226
        stamp.rs                             102
        tests.rs                             688  [test]
      len_source/                              0  (1 files)
        tests.rs                             578  [test]
    loops/                                  4656  (38 files)
      loop_shape.rs                           45
      mod.rs                                  18
      short_trip.rs                          270
      trip_count.rs                          256
      unpredictable_branch.rs                101
      loop_bounds_hoist/                    2416  (15 files)
        base.rs                              194
        bound_invariance.rs                   86
        exactness.rs                         105
        groups.rs                            377
        mod.rs                                68
        nest.rs                              419
        places.rs                             52
        run.rs                               183
        scan.rs                              246
        sites.rs                             233
        stable_callees.rs                    116
        unconditional.rs                     193
        verdict.rs                            91
        writes.rs                             53
        exactness/                             0  (1 files)
          tests.rs                           166  [test]
      loop_unroll/                          1228  (12 files)
        annotator.rs                          86
        boost_cost.rs                         77
        boost_cost_tests.rs                  129
        decide.rs                            130
        mod.rs                                43
        nested.rs                             80
        random_access.rs                     409
        secondary_induction_tests.rs         101  [test]
        small_unroll.rs                       25
        strided.rs                           143
        verdict.rs                           106
        decide/                                0  (1 files)
          tests.rs                           362  [test]
      short_trip/                              0  (1 files)
        tests.rs                             470  [test]
      trip_count/                            203  (2 files)
        additive_while.rs                    203
        additive_while/                        0  (1 files)
          tests.rs                           409  [test]
      unpredictable_branch/                  119  (3 files)
        journal.rs                            53
        journal_tests.rs                     224  [test]
        verdict.rs                            66
    memory/                                 7483  (69 files)
      abandoned_release.rs                    89
      address_taken.rs                       131
      array_count_check_downgrade.rs         180
      ctor_base.rs                           111
      ctor_init.rs                           264
      ctor_reads.rs                          124
      enum_teardown.rs                        32
      join_release.rs                         81
      launch_result.rs                        52
      mod.rs                                  33
      monitor_exclusion.rs                   132
      returns_owned_string.rs                 70
      shared_weak_usage.rs                    63
      string_accumulator.rs                  250
      zero_init.rs                           102
      alloc_routing/                         820  (9 files)
        fill_tier.rs                          29
        frontend_tests.rs                    251  [test]
        journal.rs                           157
        mod.rs                                30
        release_plan.rs                      198
        router.rs                            185
        strategy.rs                          221
        tests.rs                             557  [test]
        twisted_tests.rs                    1437  [test]
      array_count_check_downgrade/           135  (2 files)
        journal.rs                           135
        tests.rs                             345  [test]
      ffi_string_ownership/                  598  (7 files)
        candidates.rs                        166
        chosen_tests.rs                      143  [test]
        disqualify.rs                        251
        facts.rs                              86
        handed_back_tests.rs                 247  [test]
        mod.rs                                61
        run.rs                                34
      launch_result/                        1288  (7 files)
        awaited.rs                           429
        future_fields.rs                     163
        handle_sources.rs                    196
        launchers.rs                          56
        proofs.rs                            312
        release.rs                           132
        tests.rs                             382  [test]
      loop_arena_scope/                     1181  (12 files)
        checker.rs                           261
        journal.rs                            54
        journal_tests.rs                     220  [test]
        lending_tests.rs                     517  [test]
        mod.rs                               114
        origin.rs                            354
        route.rs                              60
        run.rs                                63
        scopes.rs                            163
        tests.rs                             700  [test]
        verdict.rs                           112
        verdict_tests.rs                     213  [test]
      object_sharing/                        476  (6 files)
        families.rs                           72
        mod.rs                                55
        places.rs                             92
        source.rs                             62
        stamp.rs                              77
        walk.rs                              118
      returns_owned_string/                  184  (3 files)
        callees.rs                            81
        owning_values.rs                     103
        tests.rs                             211  [test]
      thread_locality/                       913  (6 files)
        cause.rs                              91
        field_types.rs                        73
        mod.rs                                65
        run.rs                                44
        seed.rs                              357
        stamp.rs                             283
      thread_result_release/                 174  (2 files)
        mod.rs                               174
        program_tests.rs                     225  [test]
    shared/                                 2898  (18 files)
      call_graph.rs                           74
      callee_lists.rs                        117
      div_facts.rs                           170
      enumerated_calls.rs                    249
      enumerated_calls_tests.rs              100  [test]
      inline_expansion.rs                    143
      mod.rs                                  22
      mul_induction.rs                       261
      nonneg_facts.rs                        196
      purity_compose.rs                      119
      return_summary.rs                      279
      handle_flow/                          1268  (7 files)
        flow.rs                              285
        handles.rs                            91
        mod.rs                               135
        summary.rs                            56
        walk.rs                              401
        walk/                                300  (2 files)
          alias.rs                           127
          control.rs                         173
  hir_checks/                              15848  (115 files)
    allocation_count.rs                       98
    harness.rs                                28
    impl_target_shape.rs                      53
    impl_unsupported_call.rs                 128
    main_present.rs                           66
    mod.rs                                    54
    unsupported_features.rs                  142
    concurrency/                            1424  (12 files)
      closure_capture.rs                     216
      double_await.rs                         27
      handle_origins.rs                      388
      launch_check.rs                         52
      mod.rs                                  15
      type_reach.rs                          139
      double_await/                            0  (1 files)
        tests.rs                             940  [test]
      launch_check/                          587  (5 files)
        frame_form_journal.rs                 51
        handle_transport.rs                   84
        kept_stack.rs                         75
        lent_launch.rs                       377
        tests.rs                             273  [test]
    ctor_field_init/                         488  (5 files)
      facts.rs                               157
      fields.rs                              134
      mod.rs                                  51
      no_constructor.rs                       56
      rules.rs                                90
    exceptions/                              702  (5 files)
      exception_check.rs                     409
      mod.rs                                  11
      type_circuit.rs                         88
      exception_check/                       194  (2 files)
        abandoned_handles.rs                  74
        throwable_operands.rs                120
    ffi/                                     426  (5 files)
      bounded_foreign.rs                      37
      catalogued_import.rs                   151
      extern_layout.rs                       225
      extern_layout_tests.rs                 160  [test]
      mod.rs                                  13
    flow/                                   1136  (9 files)
      assignment_flow.rs                     427
      bare_return.rs                          33
      bool_condition.rs                      129
      break_continue.rs                      116
      mod.rs                                  47
      reachable_return.rs                     36
      assignment_flow/                        81  (1 files)
        loops.rs                              81
      definite_assignment/                   267  (2 files)
        collect.rs                           151
        mod.rs                               116
    ownership/                              9055  (53 files)
      borrow_escape.rs                       392
      borrowed_values.rs                     330
      closeable_check.rs                     234
      launch_borrow.rs                       125
      lent_result.rs                         124
      loop_size.rs                            53
      mod.rs                                  58
      mut_value.rs                           164
      mutate.rs                              200
      place_aliases.rs                       358
      projection.rs                           41
      receiver_move.rs                       226
      receiver_mut.rs                        243
      shared_view.rs                         143
      borrowed_values/                       242  (1 files)
        borrowed.rs                          242
      closeable_check/                       969  (5 files)
        flow.rs                              283
        release.rs                           221
        resource.rs                          164
        flow/                                301  (2 files)
          expressions.rs                     156
          loops.rs                           145
      final_exit/                           1035  (8 files)
        mod.rs                               124
        solve.rs                             168
        tests.rs                             254  [test]
        effects/                             743  (5 files)
          flags.rs                            79
          mod.rs                             138
          model.rs                           100
          statements.rs                      160
          values.rs                          266
      flow/                                 4118  (23 files)
        binders.rs                           216
        binding_state.rs                     268
        diagnostics.rs                       215
        element_views.rs                     117
        explicit_drops.rs                     56
        field_chain.rs                        91
        gifts.rs                             124
        mod.rs                               174
        one_site.rs                          117
        state.rs                             256
        tracker.rs                           300
        transfers.rs                         435
        transition_right.rs                  205
        dependents/                          461  (5 files)
          field_source_tests.rs              343  [test]
          mod.rs                             290
          source_tests.rs                    118  [test]
          sources.rs                         171
          tests.rs                           239  [test]
        transfers/                             0  (1 files)
          tests.rs                            99  [test]
        walk/                               1083  (4 files)
          branches.rs                        203
          expr.rs                            388
          mod.rs                             134
          stmt.rs                            358
      lent_result/                             0  (1 files)
        tests.rs                             396  [test]
      shared_view/                             0  (1 files)
        tests.rs                             130  [test]
    traits/                                 1025  (9 files)
      edge_arity.rs                          134
      mod.rs                                  21
      trait_conformance.rs                   259
      trait_field_gate.rs                    110
      trait_field_gate_tests.rs               55
      trait_handle_dispatch.rs               130
      trait_qualified_members.rs             135
      trait_redeclared_methods.rs             89
      value_trait_use.rs                      92
    types/                                  1023  (10 files)
      aggregate_equality.rs                  171
      carried_element_ops.rs                 280
      enum_payload.rs                         47
      mod.rs                                  23
      nullable_repr.rs                       122
      print_args.rs                           67
      range_check.rs                          89
      return_type.rs                         123
      shared_value_type.rs                    59
      window_contract.rs                      42
  hir_passes/                              93960  (612 files)
    config.rs                                295
    mod.rs                                    68
    temp_local.rs                            164
    write_effects.rs                         203
    branch_outline/                          425  (5 files)
      extract.rs                             135
      mod.rs                                  33
      pass.rs                                 64
      region.rs                              193
      tests.rs                               604  [test]
    concurrency/                            5800  (41 files)
      lent_arguments.rs                       61
      mod.rs                                   9
      native_launch.rs                        66
      machine_clone/                         788  (8 files)
        cut.rs                               108
        journal.rs                           116
        journal_tests.rs                     105  [test]
        mod.rs                                80
        plan.rs                              290
        retarget.rs                           66
        tests.rs                             211  [test]
        waiting_teardowns.rs                 128
      machine_lowering/                     4876  (30 files)
        machine.rs                           206
        mod.rs                               113
        test_hir.rs                           83  [test]
        test_programs.rs                      44  [test]
        tests.rs                            1309  [test]
        frame/                              1920  (8 files)
          departure_hoist.rs                 251
          flag_classes.rs                    313
          layout.rs                          265
          mod.rs                              15
          rebound_strings.rs                  95
          release.rs                         366
          release_nulling.rs                 398
          rewrite.rs                         217
        launch/                              372  (3 files)
          backing.rs                         221
          call_sites.rs                      145
          mod.rs                               6
        waits/                              2265  (14 files)
          extract.rs                         106
          mod.rs                              14
          normalize.rs                       383
          operand_order.rs                   195
          segments/                          775  (5 files)
            dispatch.rs                      160
            loops.rs                          89
            mod.rs                           282
            protected.rs                      70
            suspension.rs                    174
          waiting_choices/                   418  (3 files)
            by_pattern.rs                    189
            mod.rs                           229
            tests.rs                         157  [test]
          waiting_loops/                     374  (2 files)
            for_of.rs                        147
            mod.rs                           227
    dispatch/                               4192  (23 files)
      bound_dispatch.rs                      249
      float_mode.rs                           94
      mod.rs                                  14
      shared_trait_call.rs                   330
      shared_trait_destroy.rs                218
      sole_class_bodies.rs                    93
      trait_slot.rs                           44
      value_type_bodies.rs                    48
      ctor_inline/                           500  (2 files)
        mod.rs                               427
        substitute.rs                         73
      factory_inline/                        796  (4 files)
        mod.rs                               123
        shape.rs                             427
        site.rs                              246
        tests.rs                             808  [test]
      inline_trivial/                        415  (2 files)
        mod.rs                               362
        substitute.rs                         53
      param_passing/                        1391  (7 files)
        lend.rs                              200
        mod.rs                                47
        read_only.rs                         324
        read_only_tests.rs                   448
        source_tests.rs                      456  [test]
        stamp.rs                             170
        uses.rs                              202
    idioms/                                 4342  (27 files)
      gather_addresses.rs                     72
      gather_literal.rs                       76
      mod.rs                                   9
      array_idioms/                         1557  (7 files)
        alias.rs                             249
        array_move.rs                        173
        calloc_elision.rs                    172
        fission.rs                           181
        for_loop.rs                          124
        mod.rs                               261
        recognise.rs                         397
      gather_addresses/                        0  (1 files)
        tests.rs                             130  [test]
      gather_literal/                          0  (1 files)
        tests.rs                             179  [test]
      realloc_idiom/                        1273  (8 files)
        miss.rs                              117
        mod.rs                                75
        places.rs                            391
        published.rs                         207
        recognise.rs                         278
        rewrite.rs                           139
        site.rs                               66
        tests.rs                            1960  [test]
      upsert_idiom/                         1355  (7 files)
        inert.rs                             158
        mod.rs                               323
        recognise.rs                         181
        roles.rs                             200
        shape.rs                             172
        slot_preserving.rs                   321
        tests.rs                            1196  [test]
    loops/                                  9129  (52 files)
      for_of_range_end.rs                    288
      for_of_range_end_tests.rs              591
      mod.rs                                  10
      auto_vectorize/                       5257  (30 files)
        account.rs                            90
        bounds.rs                            169
        lane.rs                               46
        mod.rs                                83
        node.rs                              245
        pass.rs                               61
        refusal.rs                           246
        site.rs                               71
        tests.rs                            1617  [test]
        vectorizer.rs                        117
        walk.rs                               82
        enter/                              2335  (10 files)
          branch.rs                          179
          counted.rs                         281
          describer.rs                       173
          expr.rs                            315
          fold.rs                            128
          index.rs                           169
          logic.rs                           228
          matched.rs                         220
          mod.rs                             288
          stmt.rs                            354
        leave/                              1712  (9 files)
          chunk.rs                           233
          covered.rs                          76
          loops.rs                           149
          mask.rs                            201
          mod.rs                             146
          reduction.rs                       307
          span.rs                            255
          tail.rs                            157
          value.rs                           188
      gather_prefetch/                       622  (3 files)
        mod.rs                               336
        recognise.rs                         286
        tests.rs                            1029  [test]
      licm/                                 1193  (8 files)
        first_iteration.rs                    86
        invariance.rs                        432
        load_hoist.rs                         67
        mod.rs                                81
        pass.rs                               46
        rewrite.rs                           393
        tests.rs                            1378  [test]
        trap.rs                               88
      monotonic_break/                       429  (3 files)
        mod.rs                               173
        pattern.rs                           189
        rewrite.rs                            67
      self_tail_call/                        739  (5 files)
        eligibility.rs                        89
        journal.rs                            70
        mod.rs                                73
        rewrite.rs                           282
        transform.rs                         225
    memory/                                60512  (416 files)
      alias_pair_journal.rs                   89
      arg_owner.rs                            95
      arg_owner_tests.rs                      99
      arm_ends.rs                             79
      exception_message.rs                   325
      launched_parts.rs                      347
      launched_parts_tests.rs                197
      mod.rs                                  35
      own_arg_temps.rs                       395
      owning_tuples.rs                       279
      param_keeps.rs                          46
      param_keeps_tests.rs                   116
      param_rc_convention.rs                 376
      payload_binder_move.rs                 440
      ptr_offset.rs                          261
      rebound_shared_params.rs               144
      refcount_balance.rs                    345
      result_alias.rs                        165
      retention.rs                            80
      returned_choice.rs                     109
      returned_choice_tests.rs               185
      slot_tables.rs                          93
      caller_reach/                         2104  (8 files)
        field_writers.rs                     342
        mod.rs                                46
        name_lives.rs                        426
        reach.rs                             319
        separate_objects.rs                  189
        sole_names.rs                        352
        view_life.rs                         225
        view_life_tests.rs                   205
      drop_insertion/                      37141  (269 files)
        awaited_tests.rs                     375  [test]
        chosen_names_tests.rs                 75  [test]
        driver.rs                            160
        exit_paths_tests.rs                  926  [test]
        exit_scene.rs                        295  [test]
        mod.rs                               113
        outlived_names_tests.rs              409  [test]
        test_support.rs                      230  [test]
        tests.rs                            2030  [test]
        bindings/                          10492  (62 files)
          beyond_use.rs                      226
          borrow_alias.rs                     97
          call_moves.rs                      278
          call_positions.rs                   98
          caller_owned_params.rs             218
          classify.rs                        196
          departing.rs                       344
          departure_doors.rs                 424
          departure_kinds.rs                 215
          door_marks.rs                      181
          door_tally.rs                       92
          doors_taken_out.rs                  44
          drop_flags.rs                      379
          explicit_free.rs                   308
          flag_in_place.rs                   192
          flag_minting.rs                    170
          flag_statements.rs                 199
          flagged_stores.rs                  212
          hand_release.rs                    332
          mod.rs                              50
          moved_out.rs                       358
          net_zero_alias.rs                   73
          null_start.rs                      153
          own_param_binding.rs               310
          own_param_binding_tests.rs         132
          own_params.rs                      370
          owned_array_exit_tests.rs          141  [test]
          owner_path_twin_tests.rs           122  [test]
          owner_set.rs                        60
          partly_owned_choice.rs             107
          read_past_store.rs                 299
          read_past_store_tests.rs           188
          reclaimable_ty.rs                  117
          release_by_name.rs                 132
          release_by_name_tests.rs           253
          result_names.rs                    119
          sole_use_temps.rs                  192
          split_store.rs                     420
          surrendered_scrutinees.rs           71
          transferred.rs                      94
          value_positions.rs                 418
          flag_candidates/                  1374  (11 files)
            early_exits.rs                    80
            joins.rs                          92
            mod.rs                            68
            parted.rs                        249
            scan.rs                          357
            tests.rs                         552  [test]
            scan/                            528  (5 files)
              exits.rs                        37
              serves.rs                      224
              stored.rs                       80
              unowned_start.rs                86
              walk.rs                        101
          moved_out/                         305  (4 files)
            held_by_literals.rs               75
            held_by_literals_tests.rs        216  [test]
            narrowed_tests.rs                147  [test]
            walk.rs                          230
          parked_locals/                     692  (6 files)
            before_return.rs                 212
            before_return_tests.rs           254  [test]
            mod.rs                            93
            renames.rs                        69
            scan.rs                          318
            tests.rs                         625  [test]
        decision/                           1011  (7 files)
          facts.rs                           181
          heap_site.rs                       169
          journal.rs                         131
          mod.rs                              60
          sites.rs                           224
          store_sites.rs                      80
          table.rs                           166
        elements/                           5767  (53 files)
          appearance_modes.rs                 50
          array_aliases.rs                   162
          array_aliases_tests.rs              74
          body_values.rs                      29
          candidate_fields.rs                 58
          deferred_buffer.rs                  93
          elem_disqualifier.rs               394
          elem_ownership.rs                  336
          element_losses.rs                  108
          element_reclaim.rs                 241
          element_twin_tests.rs               66  [test]
          fresh_arrays.rs                     98
          kept_arrays.rs                     102
          kept_arrays_tests.rs                86
          lent_array_params.rs               141
          lent_objects_tests.rs              188  [test]
          lent_slot_tests.rs                 184  [test]
          mod.rs                              74
          named_slot_tests.rs                221  [test]
          operand_runs.rs                     79
          owned_array_producers.rs           152
          param_elements.rs                   83
          payload_arrays.rs                  310
          payload_arrays_tests.rs            195
          placed_names.rs                    111
          placed_names_tests.rs              107
          reclaim_lends.rs                   185
          reclaim_proof.rs                   350
          scanned_body.rs                     67
          slot_shapes.rs                     135
          slot_store_twin_tests.rs            84  [test]
          slot_values.rs                     102
          slot_values_tests.rs               140
          struct_slot_tests.rs               109  [test]
          taken_element.rs                   112
          task_slot_tests.rs                 203  [test]
          unique_array_params.rs             324
          unrowed_kinds.rs                   125
          elem_disqualifier/                 389  (4 files)
            looks.rs                         177
            parts.rs                          84
            stores.rs                        128
            tests.rs                         412  [test]
          lent_array_params/                  99  (2 files)
            borrower.rs                       99
            tests.rs                         164  [test]
          reclaim_proof/                     146  (1 files)
            named_slots.rs                   146
          reclaim_tests/                     486  (3 files)  [test]
            field_owners_tests.rs            203
            local_owners_tests.rs            175
            mod.rs                           108
          slot_departures/                   510  (4 files)
            flow.rs                          118
            mod.rs                           115
            scan.rs                          277
            tests.rs                         195  [test]
          unique_array_params/                 0  (1 files)
            tests.rs                         122  [test]
        fields/                             3101  (33 files)
          accessor_views.rs                  353
          array_view_tests.rs                315  [test]
          buffer_field_store_tests.rs        127  [test]
          carried_view_store_tests.rs        109  [test]
          constructor_view_tests.rs          102  [test]
          decline.rs                          41
          disqualifier.rs                    374
          enum_view_tests.rs                 142  [test]
          field_plan.rs                      399
          field_release.rs                   149
          field_store.rs                     413
          inside_view_tests.rs               150  [test]
          literal_field_tests.rs              99  [test]
          literal_view_tests.rs              127  [test]
          literal_views.rs                    71
          local_views.rs                     175
          match_view_tests.rs                112  [test]
          mod.rs                              60
          named_bodies_tests.rs              220  [test]
          nullable_slot_tests.rs              40  [test]
          object_view_tests.rs               194  [test]
          separate_objects_tests.rs          259  [test]
          snapshot.rs                         68
          store_order_tests.rs               123  [test]
          store_rule.rs                      221
          struct_field_replace_tests.rs      101  [test]
          struct_field_tests.rs               72  [test]
          taken_field.rs                     266
          taken_field_tests.rs               220  [test]
          whole_values.rs                    206
          written_counted_fields_tests.rs    243  [test]
          written_fields.rs                  305
          written_fields_tests.rs            362  [test]
        handles/                             820  (4 files)
          abandoned.rs                       325
          mod.rs                              10
          relaunched.rs                      251
          stores.rs                          234
        ledger/                             1894  (13 files)
          mod.rs                              15
          origin.rs                          203
          rearm.rs                           122
          release.rs                         394
          release_audit.rs                   259
          release_order.rs                   176
          scope.rs                           151
          withheld.rs                        122
          release/                           452  (5 files)
            counted_argument_tests.rs         57  [test]
            inherited.rs                      36
            lookup.rs                        133
            plan.rs                          127
            vocab.rs                         156
        position/                            148  (4 files)
          block_position.rs                   27
          discarded_value.rs                  98
          mod.rs                              12
          store_site.rs                       11
        program/                            3204  (18 files)
          callee_returns.rs                  412
          closure_env.rs                     374
          collectors.rs                      217
          enum_teardown_check.rs             160
          fresh_locals.rs                    162
          fresh_return_call_tests.rs          62  [test]
          join_ownership.rs                   43
          mod.rs                              30
          owned_object.rs                    126
          path_verdict.rs                    317
          program_facts.rs                   399
          program_facts_tests.rs             282
          program_tables.rs                  280
          recursive_return_tests.rs          177  [test]
          return_paths.rs                    153
          returns_fresh.rs                   190
          tuple_enum_literal_tests.rs         60  [test]
          unwind_owners.rs                    59
        reclaim/                            3734  (23 files)
          alias_handoff.rs                    97
          aliasing.rs                        133
          exchange.rs                        112
          exchange_store_tests.rs             57  [test]
          flow_escapes.rs                    120
          joined_displaced.rs                 80
          local_cfg.rs                       403
          local_flow.rs                      250
          local_reclaim.rs                   234
          match_arm_tests.rs                 101  [test]
          mod.rs                              33
          reassign.rs                        193
          reassign_array_tests.rs             63  [test]
          reclaim_scan.rs                    273
          shared_reclaim.rs                  205
          store_generation.rs                294
          store_rebind.rs                    429
          store_transfer.rs                  162
          string_reclaim.rs                  189
          turns/                             527  (4 files)
            leaving.rs                       157
            mod.rs                           204
            stores.rs                        166
            tests.rs                         205  [test]
        stores/                              303  (3 files)
          first_store.rs                     109
          mod.rs                               8
          nested_store.rs                    186
        unwind/                              721  (6 files)
          mod.rs                              14
          still_owned.rs                     377
          still_owned_tests.rs               321  [test]
          unwind_reach.rs                    181
          unwind_stamp.rs                     51
          unwind_withheld.rs                  98
        walk/                               5673  (34 files)
          block_tail.rs                      169
          body_facts.rs                      310
          bound_storage.rs                   124
          branch_owner.rs                    183
          callee_results.rs                   71
          carried_fields.rs                  375
          carried_fields_tests.rs            279  [test]
          cleanup_copy.rs                    112
          decl.rs                            268
          element_store.rs                   275
          emit_dec.rs                        276
          exit_chain.rs                      327
          exit_chain_tests.rs                488  [test]
          exit_retention.rs                  356
          exit_value.rs                      249
          finally_moves_tests.rs             123  [test]
          for_function.rs                    189
          handed_back_operand_tests.rs       144  [test]
          inline_elements.rs                  66
          loop_exit_tests.rs                 165  [test]
          loops.rs                           112
          match_block_twin_tests.rs           97  [test]
          mod.rs                              46
          nested_blocks.rs                   133
          return_exit.rs                     169
          rewrite.rs                         184
          site_decision.rs                   291
          stmt.rs                            300
          strong_count.rs                    116
          strong_count_tests.rs              159
          throw_exit.rs                       80
          try_defer_closure_tests.rs          79  [test]
          walker.rs                          391
          walker_ops.rs                      342
      escape/                               6656  (47 files)
        closure_tests.rs                     150  [test]
        conditional_tests.rs                 284  [test]
        dropped_place_tests.rs                77  [test]
        escaping_allocations.rs               51
        frame_confinement.rs                 220
        kept_aggregate_tests.rs              106  [test]
        mod.rs                               177
        number_read_tests.rs                  79  [test]
        one_tier.rs                          217
        origin.rs                            257
        overwritten_fields.rs                126
        owned_arena.rs                        54
        owned_graph.rs                       272
        owned_stack.rs                       128
        owned_util.rs                         95
        parked_receiver_tests.rs             153  [test]
        promoter.rs                          245
        result_tables.rs                      88
        seal.rs                              166
        stamp.rs                              82
        struct_literal_tests.rs               62  [test]
        tests.rs                            2043  [test]
        arena/                              1145  (8 files)
          mod.rs                              98
          promote.rs                         233
          frame_escape/                      814  (6 files)
            assign.rs                         56
            collect.rs                       121
            mod.rs                            46
            route.rs                          86
            visit.rs                         235
            walker.rs                        270
        collector/                           977  (4 files)
          entry.rs                           121
          mod.rs                             313
          reassign.rs                        278
          walk.rs                            265
        handover/                           2356  (13 files)
          appearances.rs                     309
          block_scope.rs                      24
          entry.rs                           153
          fate.rs                            147
          last_use.rs                        255
          mod.rs                              41
          stamp.rs                           109
          tests.rs                           547  [test]
          joined_tasks/                     1318  (5 files)
            candidates.rs                    313
            flow.rs                          387
            launches.rs                      429
            mod.rs                           189
            tests.rs                        1033  [test]
      own_arg_temps/                        3444  (23 files)
        emptied_slot.rs                       54
        emptied_slot_tests.rs                 91
        filled_in_place.rs                   159
        given_by_an_arm.rs                   120
        held_handles.rs                       48
        held_handles_tests.rs                156
        held_objects.rs                       89
        held_objects_tests.rs                216
        held_views.rs                        264
        held_views_tests.rs                  123
        holds.rs                             125
        in_place.rs                           75
        in_place_tests.rs                    138
        made_texts.rs                        101
        made_texts_tests.rs                  230
        opened_block.rs                      241
        opened_block_tests.rs                333
        operand.rs                           132
        operands.rs                          430
        owned_value.rs                        30
        super_args.rs                         37
        unnamed.rs                           141
        waits_for_a_raise.rs                 111
      rebound_shared_params/                   0  (1 files)
        tests.rs                             310  [test]
      refcount_balance/                      373  (3 files)
        count_stmts.rs                        69
        owned_value.rs                       167
        owned_value_source_tests.rs          137
      slot_class/                            144  (2 files)
        mod.rs                                90
        mutation_visitor.rs                   54
      string_acquire/                       1014  (9 files)
        container.rs                          37
        driver.rs                             47
        exception.rs                         159
        exception_tests.rs                   160
        mod.rs                                44
        owned_arrays.rs                      189
        rewriter.rs                          263
        tests.rs                             387  [test]
        views.rs                             115
      string_array_release/                  567  (3 files)
        disqualify.rs                        352
        disqualify_tests.rs                  113  [test]
        mod.rs                               215
      synth_destructors/                    3787  (19 files)
        class_crates.rs                       35
        enum_teardown.rs                     268
        enum_teardown_tests.rs               265
        explicit_tail.rs                     263
        field_cleanup.rs                     285
        field_payloads.rs                     35
        field_teardown.rs                     96
        field_teardown_tests.rs              318
        mod.rs                                76
        owned_string_fields.rs               346
        plan.rs                              170
        planned.rs                            81
        runtime_class.rs                     166
        runtime_class_tests.rs               284
        shared_slots.rs                      212
        stamp.rs                             168
        teardown_set.rs                      286
        teardown_set_tests.rs                433
        tests.rs                             931  [test]
      unzeroed_alloc/                        982  (10 files)
        bulk_copy.rs                          25
        local_uses.rs                         85
        mod.rs                                72
        nest.rs                              222
        quiet_callees.rs                      60
        scan.rs                              126
        single_loop.rs                       140
        store.rs                              94
        target.rs                            158
        tests.rs                            1865  [test]
    nullability/                            1107  (9 files)
      body_reading.rs                        191
      local_nullability.rs                   113
      mod.rs                                  12
      param_nullability.rs                   177
      param_nullability_tests.rs             258
      param_slots.rs                          71
      safe_field_narrow.rs                    72
      test_support.rs                         86  [test]
      value_needs.rs                         213
    numeric/                                4655  (18 files)
      abs_idiom.rs                           300
      const_fold.rs                          407
      const_fold_tests.rs                   1776
      mod.rs                                  11
      peephole.rs                            383
      return_widening.rs                     133
      strength_reduce.rs                     391
      mersenne_modulo/                       659  (7 files)
        dividend.rs                           97
        divisor.rs                           116
        fold.rs                              124
        journal.rs                           123
        mod.rs                               103
        tests.rs                             597  [test]
        verdict.rs                            96
      peephole/                              595  (4 files)
        bool_literal.rs                       81
        narrow.rs                            298
        three_way.rs                         132
        vector.rs                             84
    outlining/                               658  (4 files)
      capture.rs                             195
      mod.rs                                  10
      refusal.rs                              42
      scan.rs                                411
    reach/                                   538  (5 files)
      mod.rs                                 127
      reached.rs                             211
      references.rs                           64
      tests.rs                                96  [test]
      type_edges.rs                          136
    redundancy/                              965  (5 files)
      dce.rs                                 160
      mod.rs                                   5
      cse/                                   800  (3 files)
        key.rs                               295
        mod.rs                               366
        writes.rs                            139
    transforms_schedule/                     907  (3 files)
      mod.rs                                 215
      post_check.rs                          264
      pre_check.rs                           428
  pass/                                      301  (4 files)
    facts.rs                                 136
    mod.rs                                    39
    report.rs                                 34
    watch.rs                                  92
  pipeline/                                  841  (4 files)
    checks_schedule.rs                       393
    mod.rs                                    16
    program_run.rs                           343
    whole_order.rs                            89
```

### `axle_sema_core` — the shared vocabulary

What the lowering and the passes both read. Its membership rule is on its
[README](/crates/2-sema/axle_sema_core/README.md).

```
src/
  int_eval.rs                                180
  lib.rs                                      28
  options.rs                                 104
  transform.rs                               287
  assignability/                             505  (2 files)
    mod.rs                                   197
    rules.rs                                 308
  error/                                    5445  (32 files)
    code.rs                                  477
    code_wire.rs                              62
    diag.rs                                  207
    known_names.rs                            84
    mod.rs                                    29
    msg/                                    4586  (27 files)
      access.rs                              336
      annotation.rs                          245
      arith.rs                               177
      bounded.rs                              90
      bounds.rs                               56
      concurrency.rs                         150
      conversion.rs                           49
      exception.rs                           125
      flow.rs                                427
      globals.rs                              41
      integer_intent.rs                       37
      internal.rs                            351
      launches.rs                             34
      layout.rs                              141
      memory.rs                               88
      mod.rs                                  32
      name.rs                                279
      narrowing.rs                           142
      oop.rs                                 394
      ownership.rs                           439
      pattern.rs                              83
      simd.rs                                185
      target.rs                               64
      trait_binding.rs                        90
      tuple.rs                                58
      types.rs                               338
      unsupported.rs                         135
```

### `axle_sema_decisions` — the decision journal

What each pass concluded at a site and what it refused. Its contents are on its
[README](/crates/2-sema/axle_sema_decisions/README.md).

```
src/
  lib.rs                                      63
  scope.rs                                   142
  test_support.rs                             40  [test]
  call/                                     3101  (22 files)
    mod.rs                                    27
    writes.rs                                286
    writes_tests.rs                          520
    graph/                                   822  (5 files)
      edge.rs                                109
      from_hir.rs                            403
      mod.rs                                   8
      param_index.rs                         170
      sites.rs                               132
    resolution/                              560  (4 files)
      mod.rs                                   6
      released.rs                            188
      resolve.rs                             227
      trait_rows.rs                          139
    suspending/                              886  (10 files)
      derive.rs                               96
      first_wait.rs                          178
      mod.rs                                  79
      seed.rs                                 40
      site_wait.rs                           210
      stack_needs.rs                         100
      suspend_form_tests.rs                   65  [test]
      twin_wait_tests.rs                      90  [test]
      uncuttable_wait.rs                     141
      waits.rs                                42
  cfg/                                      1170  (6 files)
    loop_parts.rs                            122
    mod.rs                                    18
    unwind.rs                                401
    descent/                                 629  (3 files)
      choices.rs                              67
      handlers.rs                            158
      mod.rs                                 404
  int/                                       530  (5 files)
    bounded_slots.rs                         137
    const_eval.rs                            137
    mod.rs                                    42
    transfers.rs                             172
    ty_range.rs                               42
  loops/                                     932  (5 files)
    canon.rs                                 253
    counted.rs                               396
    cursor.rs                                252
    mod.rs                                    31
    tests.rs                                 403  [test]
  ownership/                                7277  (44 files)
    huge_tier.rs                              67
    mod.rs                                    59
    provenance.rs                            285
    provenance_tests.rs                      894
    retention.rs                             403
    locals/                                 1744  (8 files)
      clean_move_ins.rs                      357
      clean_move_ins_program_tests.rs        407
      clean_move_ins_tests.rs                125
      index_only.rs                          236
      mod.rs                                   8
      released_elsewhere.rs                  256
      sole_use_params.rs                     168
      sole_use_params_tests.rs               187
    param/                                  2122  (17 files)
      keep.rs                                242
      keep_lattice_tests.rs                  210  [test]
      mod.rs                                  32
      receiver.rs                            132
      store_away.rs                          381
      twin_keep_tests.rs                     244  [test]
      wrapped_and_address_tests.rs           132  [test]
      capture/                               655  (2 files)
        mod.rs                               299
        walk.rs                              356
      store_away/                            680  (8 files)
        body_flows.rs                        206
        forward.rs                            71
        held_inside_tests.rs                 203  [test]
        inheritance.rs                        93
        launch.rs                             45
        payload_transfer.rs                   34
        target.rs                             83
        unfollowed.rs                        148
    retention/                              1119  (10 files)
      aliases.rs                             210
      given.rs                                49
      kept.rs                                291
      lent_results.rs                        351
      released.rs                             55
      stored_types.rs                         97
      testing.rs                              66
      aliases/                                 0  (2 files)
        reading_tests.rs                     122  [test]
        tests.rs                             189  [test]
      lent_results/                            0  (1 files)
        twin_tests.rs                        113  [test]
    values/                                  584  (4 files)
      escape.rs                               66
      mod.rs                                   7
      rc.rs                                  375
      strings.rs                             136
  place/                                    1689  (10 files)
    addr_taken.rs                            107
    counts.rs                                212
    escape.rs                                247
    index.rs                                 198
    induction.rs                             187
    mod.rs                                    66
    receiver.rs                               95
    result_sources.rs                        318
    storage_names.rs                         259
    counts/                                    0  (1 files)
      tests.rs                               296  [test]
```

### `axle_sema_facts` — the shared fact layer

The derivations several pass families read. Its membership rule is on its
[README](/crates/2-sema/axle_sema_facts/README.md).

```
src/
  lib.rs                                      43
  recorder.rs                                 48
  blocker/                                  1709  (5 files)
    all.rs                                   203
    classify.rs                              230
    kind.rs                                  703
    mod.rs                                     9
    repair.rs                                564
  entry/                                     316  (4 files)
    decision.rs                               49
    mod.rs                                    10
    outcome.rs                                43
    subject.rs                               214
```

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Cross-phase order: `alloc_routing` after `unzeroed_alloc`, `trip_count` after `auto_vectorize`, `realloc_idiom` after `drop_insertion` | Stated in row comments only; not `provides` / `requires` edges | Declared `requires` / `provides` on the rows in `hir_analyses/schedule.rs` and `hir_passes/transforms_schedule/` so the kernel `Pipeline` validates them |
| Four schedules as four `Pipeline`s | Order across tables is checked by `whole_order`, not by one schedule | A single cross-table `Pipeline` in `axle_sema_kernel::pass` |
| Hand-placed steps (stages 0, 1, 10b, 13, 13b, 14, 14b, 17) | Ordered by statements in Rust bodies, outside the kernel driver; not in the observer | Rows in a schedule table; `check_pass_is_scheduled.sh` rejects new ones until then |
| `class_invariants` bit | Raised by hand in its pass body; no schedule row | A row with `flips = class_invariants` in the analyses table |
