# Sema — AST → HIR + analyses

**What.** `axle_sema` turns a parsed program into a typed, checked, annotated HIR
(`axle_hir`). `axle_sema_lowering` builds it, and `axle_sema_passes` checks and
stamps it.

**Why.** Codegen transcribes; it never re-derives a shape decision. Every such
decision is a field written by a sema pass and read by codegen
([`analyses/lowering-stamps.md`](analyses/lowering-stamps.md)).

**How to read it.** Find your question below, or read the phases in order.

## Start from the question

| Question | Read |
|---|---|
| In what order does everything run? | [`pipeline/sequence.md`](pipeline/sequence.md) |
| What stops the pipeline, and when? | [`pipeline/overview.md`](pipeline/overview.md#the-gates) |
| Why is my program refused? | [`pipeline/blocking-checks.md`](pipeline/blocking-checks.md), then [`checks/`](checks/ownership.md) |
| How does a declaration become visible before its body? | [`pipeline/pre-passes.md`](pipeline/pre-passes.md) |
| How is a pass switched off (`-O0`, LSP)? | [`pipeline/config.md`](pipeline/config.md) |
| How does the AST become HIR? | [`lowering/ast-to-hir-contract.md`](lowering/ast-to-hir-contract.md) |
| What state does lowering carry? | [`lowering/lower-ctx.md`](lowering/lower-ctx.md) |
| How is a type name resolved? | [`lowering/type-resolution.md`](lowering/type-resolution.md) |
| How is `match` lowered and proven exhaustive? | [`lowering/match-lowering.md`](lowering/match-lowering.md) |
| How is `x.name(..)` resolved? | [`lowering/method-call-dispatch.md`](lowering/method-call-dispatch.md) |
| How does `ArrayList<T>` become real code? | [`lowering/stdlib-class-synthesis.md`](lowering/stdlib-class-synthesis.md), [`lowering/stdlib-generic-monomorphisation.md`](lowering/stdlib-generic-monomorphisation.md) |
| How are constants evaluated? | [`lowering/int-eval.md`](lowering/int-eval.md) |
| What do `copy` and `own` on a struct do? | [`lowering/value-gestures.md`](lowering/value-gestures.md) |
| What may be assigned to what? | [`typing/assignability.md`](typing/assignability.md) |
| When is a nullable or a trait narrowed? | [`typing/nullable-narrowing.md`](typing/nullable-narrowing.md), [`typing/type-narrowing.md`](typing/type-narrowing.md) |
| Where do bounds facts come from? | [`typing/bounds-analysis.md`](typing/bounds-analysis.md) |
| Traits and generics | [`typing/traits-and-generics.md`](typing/traits-and-generics.md) |
| Which rewrites run? | [`transforms/overview.md`](transforms/overview.md) |
| Why is a value released, or released twice? | [`ownership-engine.md`](ownership-engine.md), [`transforms/drop-insertion.md`](transforms/drop-insertion.md) |
| Why did an optimisation not apply? | [`analyses/decision-journal.md`](analyses/decision-journal.md) |

## The phases

```text
 AST
  │  0  vet annotations, apply @target          axle_sema_lowering  lowering/select.rs
  │  1  stdlib synthesis, pre-passes, bodies    axle_sema_lowering  Lowering::run
  ▼
 HIR  (name tables frozen; gate: no error)
  │  2  pre-check rewrites                      hir_passes::transforms_schedule
  │  3  blocking checks and their rewrites      pipeline/checks_schedule.rs      (gate)
  │  4  machine lowering, reach, post-check     hir_passes                       (gates)
  │  5  analyses: stamp facts                   hir_analyses::run_all
  │  6  debug invariants, late trait checks
  ▼
 stamped HIR ──▶ codegen
```

The passes run only when lowering left no error: `ProgramRun::run` is called by
`SemaPipeline::run_recovering` on a clean program. The HIR is returned to tooling
even on error.

Four schedule tables carry phases 2, 3, 4 (post-check) and 5, each driven by the
kernel `Pipeline`.

## Public surface

The functions of `crates/2-sema/axle_sema/src/lib.rs`:

| Function | Returns | For |
|---|---|---|
| `analyze_with_opts(&Program, AnalyzeOptions)` | `Result<HirProgram, Vec<SemanticError>>` | one program, the strict door |
| `analyze_recovering(&Program, AnalyzeOptions)` | `(HirProgram, Vec<SemanticError>)` | the LSP: the HIR even when it does not compile |
| `analyze_workspace(&[CrateInput], AnalyzeOptions)` | `Result<HirProgram, Vec<SemanticError>>` | N dependency-ordered crates into one program |
| `declared_bindings(&Program, &AnalyzeOptions)` | `DeclaredBindings` | the `@wait` / `@link` a source declares, without lowering |

A workspace build gives each crate its own namespace, `pub` visibility across
crates, and crate-mangled symbols.

### `AnalyzeOptions`

| Kind | Names |
|---|---|
| Constructors | `for_user`, `for_stdlib`, `with_stdlib(meta)`, `for_stdlib_with(meta)`, `for_lsp(meta)`, `for_lsp_stdlib(meta)` |
| Builder-style choices | `with_entry_point`, `in_module`, `with_profiler`, `with_optional_passes`, `with_disabled_transforms`, `with_unreached_bodies` |

| Field | Note |
|---|---|
| `stdlib_meta`, `is_stdlib_module`, `module_path` | whose source this is, and under which module path |
| `trivial_inlining`, `entry_point` | the inliner switch; whether a missing `main` is an error |
| `unreached_bodies` | whether bodies `main` cannot reach are dropped |
| `target` | `@target` facts, `None` for the host |
| `disabled_transforms` | transforms to run without, to attribute a difference |
| `destination: HirDestination` | `Codegen` by default; `Editor`, set by the LSP presets, keeps the source shapes and spans |
| `optional_passes` | the `-O0` floor: the optional `Optimise` transforms are skipped at `OptionalPasses::Floor` |
| `simd_capabilities: SimdCapabilities` | what the emitted code executes, from the CLI's target / CPU / feature pair; the baseline by default (tests, editor) |
| `profiler: Option<&Profiler>` | borrowed, set only on `axle build --verbose` |

Callers never reach into `hir_builder`: everything goes through
`analyze_with_opts`.

| Caller | Preset | What it sets |
|---|---|---|
| the CLI | `for_user` / `with_stdlib` | |
| the LSP | `for_lsp(meta)` | `HirDestination::Editor` and `TrivialInlining::Disabled`, which preserve the original `Call` shapes hover / signature-help / goto-def need, and `EntryPoint::Optional`, so `main`-less snippets do not flood diagnostics |

`HirDestination::Editor` routes the driver to `PipelineConfig::for_lsp()`.

## Navigation

| Directory | Covers |
|---|---|
| [`pipeline/`](pipeline/) | [staged orchestration](pipeline/overview.md), [every step in order](pipeline/sequence.md), [the blocking checks](pipeline/blocking-checks.md), pre-passes, configuration |
| [`lowering/`](lowering/ast-to-hir-contract.md) | the AST→HIR contract, `LowerCtx`, and everything lowering decides |
| [`typing/`](typing/) | Assignability; nullable & type narrowing; bounds analysis; [traits & generics](typing/traits-and-generics.md) |
| [`transforms/`](transforms/) | Pre-check & post-check rewrites; [overview](transforms/overview.md) lists every row of the two transform tables in order |
| [`transforms/reach.md`](transforms/reach.md) | The bodies a binary does not analyse: which functions the entry reaches, what a dropped body changes downstream, and why a wrong verdict is a link error |
| [`transforms/local-nullability.md`](transforms/local-nullability.md) | Which bindings cannot hold a null: what a value needs, the one reading per body, the per-frame and interprocedural proofs solved as conjunctive systems, and which parameter slots are asked |
| [`checks/`](checks/) | Blocking diagnostics; [ownership E0501-E0506](checks/ownership.md); [field visibility E0004](checks/visibility.md); exceptions; flow reachability; range checks; launch checks; trait conformance |
| [`analyses/`](analyses/) | Read-only fact gathering (per-area breakdown below) |
  - [`analyses/effects.md`](analyses/effects.md) — `may_throw`, `purity`, `termination`, `cold_fn`, `ffi_string_ownership`
  - [`analyses/shape.md`](analyses/shape.md) — `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `template_body`
  - [`analyses/tail-call-inline.md`](analyses/tail-call-inline.md) — `tail_call`, `inline_decision`
  - [`analyses/lowering-stamps.md`](analyses/lowering-stamps.md) — `alloc_routing`, `index_signedness`, `scalar_signedness`, `loop_unroll`, `loop_arena_scope`, `param_abi_attrs`, `load_abi_attrs`, `access_bytes`, `call_effects`, `tail_expr`, `zero_init`, `subclass_closure`, `ffi_string_ownership`, `intrinsic_lowering`, `atomic_lowering`, `thread_locality`, `address_taken`, and `trait_dispatch_rows`, the per-`(trait, class)` dispatch-row cache
  - [`analyses/object-layout.md`](analyses/object-layout.md) — `field_inline` + `field_layout`: which owned children live inside their parent, and the order the remaining fields are packed in
  - [`analyses/value-range.md`](analyses/value-range.md) — `div_guard` + `range` + `bounds_dom` + `bounds_redundancy`: guard elision over the kernel interval lattice (signed div/mod guard, array bounds check), plus the identical-guard and wider-offset coverage elisions
  - [`analyses/relational.md`](analyses/relational.md) — `relational`: bounds-check elision that reasons **between variables**, where `value-range` reasons against constants
  - [`analyses/conditional-fault-elision.md`](analyses/conditional-fault-elision.md) — `accessor_shape` + `fault_lower` + `accessor_coalesce`: retargets a faulting call when the relational proof discharges its fault guard, and opens the `?? d` over one it cannot discharge into the callee's own guard
  - [`analyses/decision-journal.md`](analyses/decision-journal.md) — what each pass concluded **and refused**: `Blocker`, the schedule-wide `PassObserver` tier, the `integrity::decision_fields` enumeration, and `integrity::hash_program`

## Crate layout (`crates/2-sema/`)

Sema is four crates, and the dependency edges are the design.

```
axle_sema_core ◄──┬── axle_sema_lowering   AST → typed HIR; the only AST reader
 (shared words)   │
                  └── axle_sema_passes     HIR → HIR: checks, passes, analyses
                              ▲   ▲
                              │   │
                    axle_sema ┴───┘        the public API and the driver
```

The lowering and the passes do not see each other: a pass cannot ask how the HIR was produced, and lowering cannot ask what will run on it.

**The pass mechanics live one layer down**, in the L0 crate `axle_sema_kernel` (language-agnostic per R-09):

- `pass/pipeline.rs` (re-exported by `pass.rs`) — the generic `Pipeline` / `PipelineEntry` scheduler. `Pipeline::try_new` is the sole constructor and rejects a table whose `requires` labels are unmet or duplicated, in every build profile.
- `dataflow/` — the monotone-fixpoint engines:
  - least fixpoint: `grow_fixpoint` (whole-set predicate) and `propagate` (worklist over an edge relation);
  - forward: `solve_forward` over a built CFG, and `forward_dataflow_widened` (delayed widening at loop headers);
  - greatest fixpoint: `refine_greatest_fixpoint`;
  - co-inductive: `assume_verify_loop_invariants`.

Sema's checks, transforms and analyses are each authored as a schedule *table* run by that kernel. A malformed table surfaces as the internal diagnostic `SemanticError::pass_schedule_invalid` (via `axle_sema_passes::pass::report`) instead of running out of order.

### Directory map

| Sub-dir | Role |
|---|---|
| [`driver/`](#driver) | `axle_sema`: the whole-run driver — lower, then the passes |
| [`lowering/`](#lowering) | `axle_sema_lowering`: the one door into the lowering |
| [`hir_builder/`](#hir_builder) | `axle_sema_lowering`: the AST→HIR builder itself |
| [`pipeline/`](#pipeline) | `axle_sema_passes`: the one ordered run of the pass tables |
| [`hir_checks/`](#hir_checks) | Blocking diagnostics, one folder per family |
| [`hir_passes/`](#hir_passes) | HIR rewrites (pre-check, post-check, check-interleaved) |
| [`hir_analyses/`](#hir_analyses) | Read-only post-check stamps |
| [`pass/`](#pass) | The Axle half of the kernel's pass driver |
| `assignability/`, `error/`, `int_eval.rs`, `options.rs`, `transform.rs` (in `axle_sema_core`) | What lowering and the passes share — the assignability rules, the named diagnostic factories, the literal-integer evaluator, the run options and the pass names |

#### `driver/`

The whole-run driver, in `axle_sema` beside `api.rs`.

- `api.rs` — `AnalyzeOptions`, `CrateInput`, the three entry points. It splits the caller's options into what lowering reads (`LoweringOptions`) and what the passes are asked (`RunRequest`).
- `driver/orchestrate.rs` — `SemaPipeline`: lower, gate on a clean program, run the passes, sort the diagnostics.

#### `lowering/`

- `mod.rs` — `Lowering` (`of_program`, `of_workspace`, `run`) and `Lowered`; the freeze of the name tables.
- `per_crate.rs` — the per-crate loop: synthesis, name registration, body lowering.
- `exports.rs` — export recording for a workspace.
- `crate_front.rs` — the per-crate input record.
- `select.rs` — `LoweringOptions::vet_and_select`: the annotation vocabulary check and the `@target` filter.

#### `pipeline/`

- `program_run.rs` — `ProgramRun`: the late phases that run on a clean program.
- `checks_schedule.rs` — the blocking-check schedule table.
- `whole_order.rs` — the tier-rule check across all four schedule tables at once.

#### `hir_builder/`

- `mod.rs` — module wiring and re-exports.
- `pre_passes/` — AST vetting, and the lowering passes: `preregister_ids` (reservations in `preregister_reserve`), `preregister_signatures`, `field_layouts`, `method_tables`, `inheritance_check`, `inheritance_clause`, `lower_decls`. The vetting files are `annotation_check`, `target_filter`, `declared_bindings`, `link_libs` and `native_symbol_collision`; the global constants are folded by `global_const_*`, `folded_const` and `global_constants`.
- `tables/` — `names.rs` (phase-1 name → id maps), `signatures.rs` (phase-2 shape tables), `exports.rs`.
- `narrowing/` — `null_propagate.rs`, `null_scope.rs` (nullable narrowing), `type_propagate.rs`, `type_scope.rs` (type narrowing).
- Lowering folders: `ctx/`, `expr/`, `stmt/`, `function/`, `type_def/`, `types/`, `stdlib_class/`, `bounds/`.
- Other: `scope.rs`, `module_key.rs`, `rebound.rs`, `annotation/`, `visibility/`, `synthesis/`, `declaration_visitor.rs`.

#### `hir_checks/`

Blocking diagnostics, sequenced by the `checks_schedule.rs` table (run by the kernel `Pipeline`), one folder per family:

| Folder | Checks |
|---|---|
| `ownership/` | with `flow/`; `closeable_check` E0511 (`Closeable` local left open on some path) |
| `exceptions/` | `exception_check` E0005; `type_circuit` E0001 (class/exception circuit separation violation; an exception whose first field is not a `string`) |
| `concurrency/` | `double_await`; `launch_check` E0729, E0769; `closure_capture` E0734; `handle_origins` (the launch tracer `launch_check` and `exception_check` share) |
| `traits/` | `trait_conformance` E0026/E0029/E0030; `trait_field_gate` E0709; `trait_handle_dispatch` E0610. `value_trait_use` E0605 runs later, after the analyses, since it needs `trait_dispatch_rows` |
| `types/` | `aggregate_equality` E0761; `print_args` E0775; `enum_payload`; `nullable_repr`; `shared_value_type` E0789 (`share` of a `struct` / `enum` value); `return_type`; `range_check` E0517/E0518 |
| `ffi/` | `extern_layout`, `catalogued_import`, `bounded_foreign` (E0822) |
| `flow/` | reachability, missing return, definite assignment, break/continue, non-bool condition |
| `ctor_field_init/` | E0740 (a ctor that may leave a non-nullable heap field uninitialised, and the class that declares no constructor to fill one); E0777 (a derived constructor that may complete without reaching `super(...)`) |
| root | `impl_target_shape` E0783 / E0784 (a block target read through its resolved definition), `impl_unsupported_call` (a bound call to a method an impl marks `unsupported`), `allocation_count` E0762, `unsupported_features`, `main_present` |

Detail on the less obvious rows:

- **E0769** — a task's handle leaving the function while the task borrows a local that function keeps, read off the launch's `ArgHandover::Lent` stamp and traced by `concurrency/handle_origins`.
- **E0761** — `==` on a value compared as a whole (a `struct`, a tuple, a `T[N]`, a vector). Late for the same reason `extern_layout` is: "is this operand a struct" reads another type's definition.
- **E0775** — a `print` argument with no rendering; late so a `for … of` over an integer reports the loop head, not the print.
- **E0762** — an `new T[count]` whose count is a compile-time constant describing no buffer: negative, or a `header + count * sizeof(elem)` total leaving `u64`. A constant count is read while compiling, so no runtime guard can stand in front of it — the refusal has to be a diagnostic.
- **`harness.rs::for_each_user_function`** owns the shared iterate-user-functions skeleton. It skips `is_native` only: stdlib carried bodies are NOT skipped there, and a check that must ignore them adds that guard itself.

#### `hir_passes/`

HIR rewrites. The pre-check and post-check ones are two tables in
`hir_passes/transforms_schedule/` (entry points `run_pre_check` /
`run_post_check`); the toggle table and the presets stay in
`hir_passes/config.rs`.

| Where the pass runs | Modules |
|---|---|
| Pre-check table | listed below this table |
| Post-check table | listed below this table |
| Blocking table, among the checks | `payload_binder_move`, `own_arg_temps`, `rebound_shared_params`, `param_rc_convention`, `local_nullability`, `refcount_balance`, `shared_trait_call`, `drop_insertion/`, `shared_trait_destroy`, `return_widening` |
| Analyses table | `numeric/mersenne_modulo/`, the body of the `mersenne_modulo` row: it reads `range`'s intervals, which no transform row can |

The two transform tables, in row order (module names):

```text
pre-check   owning_tuples
            native_launch · machine_clone · lent_arguments · site_constructor
            returned_choice · synth_destructors · bound_dispatch · param_keeps
            object_sharing · crate_symbols
            param_passing · for_of_range_end · const_fold · peephole · abs_idiom
            array_idioms · retention · result_alias · factory_inline · ctor_inline
            returns_owned_string · launched_parts
            escape (escape_analyse, escape_promote)
            upsert_idiom · string_acquire · returns_owned_string_after_acquire
            param_keeps_after_acquire · materialize_temps

post-check  inline_trivial · self_tail_call · const_fold_cleanup · peephole_cleanup
            safe_field_narrow · div_guard · gather_literal · gather_addresses
            licm · cse · dce · branch_outline · unzeroed_alloc · monotonic_break
            auto_vectorize · gather_prefetch · strength_reduce · ptr_offset
            slot_class
```

`div_guard`'s body lives in `hir_analyses/arithmetic/div_guard.rs`.

`window_proof`, the first row of the blocking table, is run by
`hir_analyses/bounds/range`; its verifier is `hir_checks::window_contract`.

`hir_passes::LocalMinter` is the single pass-temporary local minter. It is
seeded past every id the function has ever minted, not one past the current
maximum, since `locals` carries holes. `licm`, `self_tail_call`,
`drop_insertion`, `upsert_idiom` and machine lowering use it.

#### `hir_analyses/`

Read-only post-check stamps, driven by `hir_analyses::run_all` over the
analyses table.

| File | Holds |
|---|---|
| `schedule.rs` | the ordered rows |
| `schedule_row.rs` | the row type, the run context, the `optional` marker and the `analysis!` / `rewrite!` macros that write a row |
| `schedule_calls.rs` | the call-contract rows (`address_taken`, `call_convention`, `failure_record`, `return_pointer_claim`, `window_claims`), spliced in after `abandoned_release` |
| `schedule_bounds.rs` | the bounds-family rows (`range` / `bounds_dom` / `bounds_redundancy`, then the relational-fault group through the three `*_post_fault` rows), spliced back at their two points, `template_body` / `realloc_idiom` sitting between them |

**Rows, in order:**

```
error_numbering · may_throw · read_only_forwarding · tail_call · call_effects · purity · termination
cold_fn · arena_usage · nofree · ctor_init · zero_init · loop_shape
alloc_routing · loop_arena_scope · trip_count · loop_unroll
entry_buffer_counts · len_source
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

`accessor_coalesce/` is three files: `shape.rs` the accessor table and the
opening, `rewrite.rs` the walk, `mod.rs` the soundness statement.

**Run earlier.** Some stamps need a pre-rewrite HIR shape and are rows of earlier
tables:

- `site_constructor`, `object_sharing` and `crate_symbols`, among the rows
  that open the pre-check table.
- `returns_owned_string`, a row of the pre-check table. It runs twice: before
  `escape_analyse` and `string_acquire`, which consult it, and again after it, so a view the
  transform wrapped in `__string_clone` is seen as the caller's to free.
- `ffi_string_ownership`, the last row of the blocking table.

**`analyses_run` bits.** Each row flips its bit through `HirProgram::mark_analysis_ran`, the mask's one write door, via the schedule's `on_ran` hook, so `assert_analyses_ran` (debug build) catches any pass that didn't execute before codegen consumed the program.

Rows with no `flips` entry are the ones whose stamp is default-safe, most of them:

| Row(s) | Why an un-run pass is safe |
|---|---|
| `join_release` / `thread_result_release` / `abandoned_release` | an absent release is a leak, never a double free — mandatory all the same, since the leak is real |
| `scalar_signedness` | defaults to the conservative `Signed` |
| `nofree` | only ever *adds* a `nofree` flag to `purity`, so an un-run pass leaves the strict body-local classification untouched |
| `callee_writes` / `callee_writes_final` | an unstamped function reads `Anything`, so every reader keeps its cache, relation and guard |
| `len_source` / `field_len` | only ever move a length stamp towards a constant |
| `range` / `bounds_dom` / `bounds_redundancy` / `relational` / `accessor_shape` / `fault_lower` / `accessor_coalesce` / `positive_range` / `loop_invariant_divisor` (and the `div_guard` transform row) | an un-run pass keeps every guard and every faulting call |
| `thread_locality` | an un-run pass, or a program with no `Shared<T>`, keeps every class on the atomic refcount path |
| `trait_box_synth` | verified through the dispatch it emits |
| `loop_bounds_hoist` | an un-run pass keeps every per-iteration guard |
| `nonneg_params` | an un-seeded parameter keeps the signed lowering |
| `short_trip` | an un-run pass leaves the directive `loop_unroll` chose, which is the back end's default for the loop |
| `trip_count`, `array_count_check_downgrade`, `assume_utility`, `access_bytes` | a node it never reached keeps the `Reinterpreted` default, which states nothing |
| `field_receiver` | a field read it never reached keeps `Value`, which loads the receiver whole |

Other cases:

- **Bits raised inside the pass body.** `accessor_shape` and `class_invariants` — they call `mark_analysis_ran` themselves, so grepping for `on_ran` will not find them; read the pass before concluding it has none.
- **Mechanisms, not rows.** Ten modules in `hir_analyses/shared/`: `call_graph`, `callee_lists`, `div_facts`, `enumerated_calls`, `handle_flow`, `inline_expansion`, `mul_induction`, `nonneg_facts`, `purity_compose`, `return_summary`. A row calls one and records the answer it returns, so a mechanism has no conservative default to state and needs no row.

#### `pass/`

The Axle half of the kernel's pass driver, read by all four schedule tables and owned by none. None of the three files derives anything from a program, which is what keeps them out of `axle_sema_facts`.

- `facts.rs`: `FactSet` / `SemaFact`, *which* facts exist. A row declares what its
  rewrite destroys and the driver clears it.
  - An invalidation **clears**, it does not recompute. The conservative direction
    inverts here, so a row declares a fact only when it genuinely breaks it.
  - The body stamps (`AnalysesRun::body_stamps`) work the other way round: every
    changed row clears them unless it declares `keeping_body_stamps`. That is
    either because nothing they read moved, or because the row re-derived and
    republished them after its own rewrite
    (`HirProgram::record_body_stamps_fresh`, called by `branch_outline`).
- `report.rs` — the one sink turning a kernel `OrderError`, or a refused request to drop a mandatory transform, into `SemanticError::pass_schedule_invalid`.
- `watch.rs` — the observer at the single loop driving every pass: did it run, did the program come out different.

The facts more than one of those families reads live one layer down, in
[`axle_sema_facts`](/crates/2-sema/axle_sema_facts/README.md):

- the call-site → body resolution and the graph built from it;
- the one HIR→CFG descent and the unwind-site list;
- the place classifiers: transparent-wrapper peel, root binding, loop-relative index, written locals;
- the ownership tables: retention, parameter store-away and capture, refcount co-ownership, the move predicates, the owned-`String` producers;
- the integer window/transfer pair;
- the transitive frame-suspension set the machine clone reads.

Each is there because two passes that run too far apart to share a stamped field
must answer the same question identically. A disagreement is a double free or an
unguarded access rather than a missed optimisation.

The crate boundary is what holds it: nothing in that layer can reach back up into a pass family.

Entry-point flavours of `AnalyzeOptions`:

- `for_user` — standard, no stdlib metadata wired (tests / early bring-up).
- `for_stdlib` — building stdlib modules themselves; relaxes `E0014` for implicit exception classes; makes the entry point optional.
- `with_stdlib(meta)` — user program against an externally-supplied stdlib (production CLI / LSP path after `OnceLock` deserialisation).
- `for_stdlib_with(meta)` — stdlib `.axle` source compiled against externally-supplied metadata (e.g. when stdlib classes extend types declared in `axle_runtime/axle/lang.axle`).
- `for_lsp(meta)` — editor preset: `with_stdlib(meta)` with the HIR bound for an editor, trivial inlining disabled and the entry point optional, so the orchestrator selects `PipelineConfig::for_lsp()` and IDE queries see the user's original expression shapes.
- `for_lsp_stdlib(meta)` — `for_lsp(meta)` with `is_stdlib_module` on, for a document inside the stdlib's own source tree: it is held to the stdlib's rules, its annotation vocabulary (`@wait`) included.

## Read-only analyses

These run after the blocking checks via `hir_analyses::run_all` (the
schedule table in `hir_analyses/schedule.rs`, run in declared order by
the kernel `Pipeline`; each row flips one `analyses_run` bit for the
`assert_analyses_ran` debug invariant). Their results are stamped on
the HIR and consumed by codegen and later passes.

The modules are grouped by **the fact they stamp**, not by the Rust type they
touch: `effects/`, `bounds/`, `length/`, `arithmetic/`, `memory/`, `layout/`,
`dispatch/`, `abi/`, `loops/`, and `shared/` for the mechanisms no row runs.
`mod.rs` re-exports every module, so `crate::hir_analyses::<pass>` names it
wherever the folder put it. Each folder's `mod.rs` says what its family
answers. The rows, then:

- **`may_throw`** — transitive throw set per function. Drives the
  `axle_has_exception` post-call poll skip.
- **`read_only_forwarding`** — a call argument that is the function's own
  read-only struct parameter, passed on whole to a read-only parameter. Drives
  the omitted argument copy in codegen and the `tail_call` gate below.
- **`tail_call`** — `Return(Some(Call(_)))` whose args are all
  by-value scalars or such forwarded parameters. Drives the LLVM `tail` qualifier.
- **`purity`** — per-function memory effects. Drives `memory(none)` /
  `readonly` / `writeonly` plus `nofree` / `nosync`.
- **`termination`** — divergent shapes (`while (true)` without break,
  …). Drives `mustprogress`.
- **`alloc_routing`** — picks the allocation tier (stack / arena /
  libc / huge-page / shared / stdlib-FFI) for every alloc-shaped HIR
  node. Codegen dispatches on the stamped variant.
- **`index_signedness`** — stamps `idx_signedness` (on read and
  lvalue-index nodes) / `range_signedness`. Drives `zext` vs `sext` and
  `ULT` vs `SLT`. The known-nonneg local set is private to the pass, not
  mirrored onto `HirLocal`.
- **`div_guard`** / **`range`**: guard-elision analyses, both default-safe (an
  un-run pass keeps every guard). See
  [`analyses/value-range.md`](analyses/value-range.md).
  - `div_guard` is a row of the post-check transform table, ahead of `licm`. It
    drops the signed `div`/`mod` UB guard on a positive-literal divisor or a
    bounded slot whose window floor is `>= 1`.
  - `range` is a forward interval analysis over the kernel lattice, with loop
    threshold-widening. It stamps `BoundsCheckPolicy::Elided` on every array
    index proven within `[0, N)` of the constant length stamped on the access.
- **`loop_unroll`** — combines `@vectorize` / `@unroll` user
  annotations with the heuristic detectors moved out of codegen
  (small-trip + nested, non-affine indexed read, strided scatter).
- **`loop_arena_scope`** — flags loops whose body allocates into the
  arena without leaking refs past the iteration. Codegen brackets
  the body with `axle_arena_mark` / `axle_arena_reset_to_mark`.
- **`param_abi_attrs`** / **`load_abi_attrs`** — `nonnull` / `noundef`
  stamps for parameters and field loads respectively. Single
  predicate `HirType::is_nonnull_pointer`.
- **`subclass_closure`** — the inheritance closure for both circuits, cached
  once: exceptions **inclusive** on `HirProgram::subclass_closure`, classes
  **strict** on `ClassFacts::descendants`. Codegen's exception dispatch and
  `x is C` both read a stamp in O(1) instead of re-walking the class table.
- **`thread_locality`**: per-class proof that a `Shared<T>` handle never crosses a
  `spawn` boundary. It stamps `RefcountAtomicity::Plain` on the class's
  `RefcountInc` / `RefcountDec` nodes, so codegen drops the `atomicrmw` and the
  last-drop fence for a plain load/add/sub/store.
  - Seeds: every `spawn` site's resolved target(s), plus every `extern "C" fn`
    signature (the FFI thread channel), then closed over the class-field graph.
  - It runs after `trait_dispatch_rows`, so a `spawn` through a trait-typed
    receiver resolves to every concrete override.
  - Empty output (un-run, or no `Shared<T>` in the program) keeps every class on
    the conservative atomic path.
- **`ffi_string_ownership`** — marks locals holding owned
  `AxleString` returned from `#[axle_native]` shims so codegen
  knows when to emit `axle_string_free` at function exit.
- **`escape`** (in `hir_passes/memory/escape/`) — two-pass collector +
  promoter. Peels `Field`, `Index`, `Deref` chains; promotes
  non-escaping allocations to `alloca` (stack) or routes them to the
  per-function arena.

## Blocking checks

Run before any HIR rewrite that depends on their decisions. Diagnostics carry their span and an actionable hint; the checker collects every error in the function before returning, never bails on the first one.

- **Ownership** — `mut` / `own` parameter prefixes (+ `Shared<T>` type) drive consume / borrow tracking. Descends into the bodies of `Throw`, `TryCatch`, `Synchronized`, `SuperCall` and `Defer`.
- **Exception** — every thrown or propagated exception must be listed in the enclosing `!` error set or caught (E0005).
  - Throwing a non-exception value is rejected (E0001, `throw_non_exception` / `catch_non_throwable`).
  - A throwable is its own kind of type (`HirTypeDef::Exception`), not a class found by name.
  - The rule is the same on both sides of the stdlib seam: one error model, no unchecked exemption.
- **Type** — assignability, nullable narrowing, bounds inference (`N < i` mirror form, `i == N` equality narrowing on `Add` / `Sub` / `Mul`).
- **Flow reachability** — unreachable-code detection, missing-return detection on non-`void` functions, try-catch exhaustiveness.

## Verification surface

Two harnesses lock the pipeline beyond the per-pass unit tests:

- **Cross-pass invariants** — `crates/2-sema/axle_sema/tests/invariants.rs`
  pins the inter-pass contracts (pass ordering, stamp presence,
  cleanup coverage — e.g. `ctor_invoking_alloc_carries_unwind_cleanup_stamp`).
  Any change to the pipeline order must keep the suite green.
- **Fuzz oracle** — `crates/7-dev/axle_fuzz/fuzz_targets/fuzz_sema.rs` runs
  arbitrary source through the full pipeline and validates every `Ok`
  HIR against the structural oracle in `crates/7-dev/axle_fuzz/fuzz_targets/invariants.rs`
  (no surviving `HirType::Error`; program-wide-unique `HirNodeId`s —
  the ids the unwind-cleanup stamps key on).

## Layer

L2. Pure. No I/O, no globals, no `process::exit`. Diagnostics returned via `Vec<SemanticError>`, never printed.

## See also

- [`../overview/pipeline.md`](../overview/pipeline.md) — sema's place in the pipeline
- [`../codegen/README.md`](../codegen/README.md) — the HIR consumer
- [`../lsp/README.md`](../lsp/README.md) — the other HIR consumer; what `for_lsp()` mode preserves and why
- [`../memory/`](../memory/) — ownership keywords + escape analysis sema stamps
- [`../errors/`](../errors/) — catalogue of E0xxx codes emitted

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Fuzz oracle as a libFuzzer target | `fuzz_sema` runs only under the nightly `crates/7-dev/axle_fuzz` workspace; the stable mirror `crates/6-tools/axle_cli/tests/integration/hir_well_formed.rs` carries the same two invariants | the nightly `crates/7-dev/axle_fuzz/fuzz_targets/fuzz_sema.rs`, which already includes `invariants.rs` |