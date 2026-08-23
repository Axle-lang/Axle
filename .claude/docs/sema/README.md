# Sema — AST → HIR + analyses

Sema transforms the AST into HIR and stamps every semantic decision (typing, ownership, exceptions, escape, effects) that codegen consumes.

## Public surface

```rust
pub fn analyze_with_opts(
    program: &axle_ast::Program,
    opts:    AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>>;

// Workspace path: N dependency-ordered crates → one HirProgram with
// crate-aware name resolution, `pub` visibility, and crate-mangled symbols.
pub fn analyze_workspace(
    crates: &[CrateInput],
    opts:    AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>>;
```

`AnalyzeOptions` constructors: `for_user`, `for_stdlib`, `with_stdlib(meta)`, `for_stdlib_with(meta)`, `for_lsp(meta)`; builder-style toggles `with_inline_trivial(bool)`, `with_require_main(bool)`, `with_strict_error_model(bool)`, `with_profiler(&Profiler)`. The struct carries `stdlib_meta`, `is_stdlib_module`, `inline_trivial`, `simd_capabilities: Option<SimdCapabilities>` (populated by the CLI from the codegen-side host scrape, `None` in tests), `require_main`, `strict_error_model`, and a borrowed `profiler: Option<&Profiler>` (set only on `axle build --verbose`).

Callers never reach into `hir_builder` — everything goes through `analyze_with_opts`. The CLI uses `for_user` / `with_stdlib`; the LSP uses `for_lsp(meta)` — the named preset that sets `inline_trivial = false` (preserving original Call shapes hover / signature-help / goto-def need) and `require_main = false` (so `main`-less snippets don't flood diagnostics). The `inline_trivial = false` signal routes the orchestrator to `PipelineConfig::for_lsp()`.

## Navigation

| Directory | Covers |
|---|---|
| [`tree.md`](tree.md) | **Module inventory, counted** — every module, its size, and the pipeline stage it belongs to. Answers *where* a decision is taken and *how many* there are by lookup instead of a tree walk. The directory taxonomy and the phase taxonomy are different partitions, and this page is where that shows. |
| [`pipeline/`](pipeline/) | 6-stage orchestration, pre-passes, configuration |
| [`lowering/`](lowering/) | AST→HIR contract; `LowerCtx`; type resolution; [match lowering](lowering/match-lowering.md); stdlib class synthesis; [generic monomorphisation](lowering/stdlib-generic-monomorphisation.md); int eval |
| [`typing/`](typing/) | Assignability; nullable & type narrowing; bounds analysis; [traits & generics](typing/traits-and-generics.md) |
| [`transforms/`](transforms/) | Pre-check & post-check rewrites; [overview](transforms/overview.md) lists all 19 passes in order |
| [`checks/`](checks/) | Blocking diagnostics; [ownership E0501-E0508](checks/ownership.md); exceptions; flow reachability; range checks; async gates; trait conformance |
| [`analyses/`](analyses/) | Read-only fact gathering (per-area breakdown below) |
  - [`analyses/effects.md`](analyses/effects.md) — `may_throw`, `purity`, `termination`, `cold_fn`, `ffi_string_ownership`
  - [`analyses/slot-preserving.md`](analyses/slot-preserving.md) — `slot_preserving`, what may run while a container slot is live
  - [`analyses/shape.md`](analyses/shape.md) — `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `template_body`
  - [`analyses/tail-call-inline.md`](analyses/tail-call-inline.md) — `tail_call`, `inline_decision`
  - [`analyses/lowering-stamps.md`](analyses/lowering-stamps.md) — `alloc_routing`, `index_signedness`, `scalar_signedness`, `loop_unroll`, `loop_arena_scope`, `param_abi_attrs`, `load_abi_attrs`, `call_effects`, `tail_expr`, `zero_init`, `subclass_closure`, `ffi_string_ownership`, `intrinsic_lowering`, `thread_locality`, `address_taken`. (`trait_dispatch_rows` is the per-`(trait, class)` dispatch-row cache, also driven by `run_all`, followed by `thread_locality` and `trait_box_synth`.)
  - [`analyses/object-layout.md`](analyses/object-layout.md) — `field_inline` + `field_layout`: which owned children live inside their parent, and what order the remaining fields are packed in. Both store a side table whose absent entry is the identity, so an excluded type lays out exactly as declared
  - [`analyses/value-range.md`](analyses/value-range.md) — `div_guard` + `range` + `bounds_dom`: guard-elision analyses (signed div/mod UB guard, array bounds check) over the kernel interval lattice, plus the identical-guard (dominance) elision that needs no value proof at all
  - [`analyses/relational.md`](analyses/relational.md) — `relational`: bounds-check elision that reasons **between variables** where `value-range` reasons against constants. The difference-bound domain, the forward dataflow over the CFG, class-invariant inference and verification, the interprocedural entry-fact tier, and the measured limits
  - [`analyses/conditional-fault-elision.md`](analyses/conditional-fault-elision.md) — `accessor_shape` + `fault_lower`: a general mechanism (not a container feature) that retargets or refines a faulting call when the relational proof discharges its fault guard
  - [`analyses/decision-journal.md`](analyses/decision-journal.md) — what each pass concluded **and refused**: `Blocker` (the mirror of `Reason`), the schedule-wide `PassObserver` tier, the shared `decision::fields` enumeration the annotated dump and the fingerprint both walk, and `program::hash_program` — which reaches the other three levels a decision is stamped at (local, function, program-level side table)

## Crate layout (`crates/2-sema/axle_sema/src/`)

Sema is organised as four sibling top-level modules — the heavy AST→HIR
builder, plus three thematic post-build groupings, so each surface
(analyses / checks / passes) has its own pub directory.

The pass *mechanics* live one layer down, in the L0 crate
`axle_sema_kernel` (language-agnostic per R-09): `pass.rs` provides the
generic `Pipeline` / `PipelineEntry` driver — `Pipeline::try_new` is the
sole constructor and rejects a table whose `requires` / `forbids` edges
are unmet or duplicated, in every build profile. Each row also declares a
`PassTier` (`Verify` / `Lower` / `Optimise`), and `check_order` holds two
rules over it: no `Optimise` row precedes a `Verify` row, and nothing
`Verify` or `Lower` `requires` an `Optimise` row — which is what makes an
optional pass genuinely removable. `dataflow/` provides the
monotone-fixpoint engines: the least-fixpoint pair `grow_fixpoint`
(whole-set predicate) and `propagate` (worklist over an edge relation),
the structured `forward_dataflow` family (plain / converged / widened),
the greatest-fixpoint refiner `refine_greatest_fixpoint`, and the
co-inductive `assume_verify_loop_invariants`. Sema's checks, transforms
and analyses are each authored as a schedule *table* run by that kernel;
a malformed table surfaces as the internal diagnostic
`SemanticError::pass_schedule_invalid` (via
`hir_shared::schedule_report`) instead of running out of order.

| Sub-dir | Role |
|---|---|
| `hir_builder/` | The AST→HIR builder itself: `mod.rs` (`build_with_ctx`, a one-line delegator to `SemaPipeline::new(ast, ctx, profiler).run()`) + `pipeline/` (`orchestrate.rs` = `SemaPipeline` named-stage driver for the late phases, `front.rs` = the per-crate lowering half — synthesis, name registration, exports, body lowering, crate-symbol mangling, `checks_schedule.rs` = the blocking-check schedule table), `ctx/`, `expr/`, `stmt/`, `function/`, `passes/` (pre-passes: `preregister_ids`, `preregister_signatures`, `field_layouts`, `lower_declarations`), `type_def/`, `types/`, `stdlib_class/`, `bounds/`, `int_eval/`, `scope.rs`, `tables/`, `synthesis.rs`, `declaration_visitor.rs`, `null_propagate.rs`, `null_scope.rs`, `util/`. |
| `hir_checks/` | Blocking diagnostics, sequenced by the `checks_schedule.rs` table (run by the kernel `Schedule`): `ownership/` (with `flow/`), `exception_check`, `flow/` (reachability + non-bool condition), `ctor_field_init` (E0740 — a ctor that may leave a non-nullable heap field uninitialised), `return_type`, `range_check`, `double_await`, `async_check` (E0721-E0726 — async state-machine structural gates), `closeable_check` (E0511 — `Closeable` local without `close()`), `closure_capture` (E0734 — capturing closure crossing a concurrency boundary), `trait_conformance` (E0026/E0029/E0030), `type_circuit` (E0001 — a class/exception circuit separation violation), `enum_payload` (E0001 — a variant payload shape the tag-keyed teardown cannot release; a payload-free `enum` is admitted, a payload-bearing one is not), `nullable_repr` (E0001 — `T | null` over a value type that owns a resource, which the tagged `{ present, value }` form cannot release), `unsupported_features`, `main_present`. The two both answer a question about *another type's definition*, which is why they are checks and not rules inside the lowering: during `type_def` a type declared further down the file is still an empty placeholder, so the same source would be accepted or rejected by declaration order. `value_trait_use` (E0605) and `trait_field_gate` (E0709) run later, from `orchestrate.rs`, after the analyses (both need `trait_dispatch_rows`). `harness.rs::for_each_user_function` owns the shared iterate-user-functions skeleton (skips `is_native` only — stdlib carried bodies are NOT skipped there; a check that must ignore them adds that guard itself). |
| `hir_passes/` | HIR rewrites. The pre-check / post-check ones are two pass tables in `hir_passes/transforms_schedule/` (entry points `run_pre_check` / `run_post_check`; the toggle table + presets stay in `hir_passes/pipeline.rs`). Pre-check: `const_fold`, `peephole`, `abs_idiom`, `array_idioms`, `ctor_inline/`, `escape/`. Post-check: `inline_trivial/`, `self_tail_call/`, `const_fold`/`peephole` cleanup, `safe_field_narrow`, `licm/`, `cse`, `dce`, `uninit_alloc/`, `monotonic_break/`, `auto_vectorize/`, `strength_reduce`, `slot_class/`. The check-interleaved transforms (`param_rc_convention`, `refcount_balance`, `field_reclaim/`, `drop_insertion/`, `return_widening`) are rows of the `checks_schedule.rs` table. `hir_passes::LocalMinter` is the single pass-temporary local minter (seeded one past the current max `LocalId`; used by `cse`, `self_tail_call`, `drop_insertion`, async normalize). |
| `hir_analyses/` | Read-only post-check stamps driven by `hir_analyses::run_all` over the `hir_analyses/schedule.rs` table, in order: **53 rows**, `may_throw`, `tail_call`, `call_effects`, `purity`, `termination`, `cold_fn`, `arena_usage`, `nofree`, `ctor_init`, `zero_init`, `loop_shape`, `alloc_routing/`, `loop_arena_scope`, `trip_count`, `loop_unroll/`, `len_source`, `buf_count`, `index_signedness/`, `scalar_signedness`, `div_guard`, `range/`, `bounds_dom/`, `bounds_redundancy/`, `template_body`, `realloc_idiom`, `relational/`, `accessor_shape`, `fault_lower`, `positive_range`, `loop_invariant_divisor`, `main_signature`, `tail_expr`, `param_abi_attrs`, `param_ref_attrs`, `load_abi_attrs`, `inline_decision`, `subclass_closure`, `trait_dispatch_rows`, `thread_locality/`, `trait_box_synth`, `trait_impl_closure`, `rtti_layout`, `field_inline`, `field_layout`, `shared_weak_usage`, `loop_bounds_hoist/`, `intrinsic_lowering`, `address_taken`, `nonneg_params`, `length_narrowing`, `malloc_check_downgrade`, `assume_utility`, `hash_key_usage`. Two more — `returns_owned_string` and `ffi_string_ownership` — run earlier (in `pipeline/orchestrate.rs`) because they need a pre-rewrite HIR shape. Each row flips its bit on `HirProgram::analyses_run` via the schedule's `on_ran` hook so `assert_analyses_ran` (debug build) catches any pass that didn't execute before codegen consumed the program. Seventeen rows carry no bit because their stamp is default-safe — `scalar_signedness` (defaults to the conservative `Signed`), `nofree` (only ever *adds* a `nofree` flag to `purity`, so an un-run pass leaves the strict body-local classification untouched), `len_source` (only ever moves a length stamp towards a constant), `div_guard` / `range` / `bounds_dom` / `bounds_redundancy` / `relational` / `accessor_shape` / `fault_lower` / `positive_range` / `loop_invariant_divisor` (an un-run pass keeps every guard and every faulting call), `thread_locality` (an un-run pass, or a program with no `Shared<T>`, keeps every class on the atomic refcount path), `trait_box_synth` (verified through the dispatch it emits), `loop_bounds_hoist` (an un-run pass keeps every per-iteration guard), and `nonneg_params` (an un-seeded parameter keeps the signed lowering). `buf_count` is the exception among the bitless rows: it *removes* a stale `static_buf_count` rather than adding a stamp, so skipping it restores the hazard its consumers read — what holds it is the asserted `EXPECTED_ORDER` row, not a runtime bit. |
| `hir_shared/` | Shared foundation for the post-lowering passes — each module exists because two passes that run too far apart to share a stamped field must answer the same question identically: `ownership_facts.rs` (`OwnershipFacts` — the one call-target → `FunctionId` resolver + per-parameter / per-ctor `own` ownership table, built once and read by escape, `drop_insertion` and `ffi_string_ownership`), `param_capture.rs` (`captured_params` — the one parameter-escape walk, read by `param_rc_convention` in the check phase and `param_ref_attrs` in the analyses phase; a disagreement frees a block another owner still references), `local_writes.rs` (`written_locals` — the written-binding set read by `const_fold` before propagating a `let` and by `len_source` / `buf_count` before trusting a buffer's count), `reclaim_facts.rs` (the move predicates shared by `field_reclaim` and `drop_insertion::local_reclaim`), `string_facts.rs` (the shared owned-`String` producer predicate read by `returns_owned_string` and `ffi_string_ownership`), `schedule_report.rs` (the one sink turning a kernel `OrderError` into `SemanticError::pass_schedule_invalid`). |
| `assignability/`, `typing/`, `pretty/`, `error/` | Supporting modules — assignability rules, nullable narrowing helpers, HIR pretty-printer, named diagnostic factories. |

Entry-point flavours of `AnalyzeOptions`:
- `for_user` — standard, no stdlib metadata wired (tests / early bring-up).
- `for_stdlib` — building stdlib modules themselves; relaxes `E0014` for implicit exception classes; flips `require_main` off.
- `with_stdlib(meta)` — user program against an externally-supplied stdlib (production CLI / LSP path after `OnceLock` deserialisation).
- `for_stdlib_with(meta)` — stdlib `.axle` source compiled against externally-supplied metadata (e.g. when stdlib classes extend types declared in `axle_runtime/axle/lang.axle`).
- `for_lsp(meta)` — editor preset: `with_stdlib(meta)` with `inline_trivial` and `require_main` off, so the orchestrator selects `PipelineConfig::for_lsp()` and IDE queries see the user's original expression shapes.

## Read-only analyses

These run after the blocking checks via `hir_analyses::run_all` (the
schedule table in `hir_analyses/schedule.rs`, run in declared order by
the kernel `Schedule`; each row flips one `analyses_run` bit for the
`assert_analyses_ran` debug invariant). Their results are stamped on
the HIR and consumed by codegen and later passes :

- **`may_throw`** — transitive throw set per function. Drives the
  `axle_has_exception` post-call poll skip + `nounwind`.
- **`tail_call`** — `Return(Some(Call(_)))` whose args are all
  by-value scalars. Drives the LLVM `tail` qualifier.
- **`purity`** — per-function memory effects. Drives `memory(none)` /
  `readonly` / `writeonly` plus `nofree` / `nosync`.
- **`termination`** — divergent shapes (`while (true)` without break,
  …). Drives `willreturn` / `mustprogress`.
- **`alloc_routing`** — picks the allocation tier (stack / arena /
  libc / huge-page / shared / stdlib-FFI) for every alloc-shaped HIR
  node. Codegen dispatches on the stamped variant.
- **`index_signedness`** — stamps `idx_signedness` (on read and
  lvalue-index nodes) / `range_signedness`. Drives `zext` vs `sext` and
  `ULT` vs `SLT`. The known-nonneg local set is private to the pass, not
  mirrored onto `HirLocal`.
- **`div_guard`** / **`range`** — guard-elision analyses (see
  [`analyses/value-range.md`](analyses/value-range.md)). `div_guard`
  drops the signed `div`/`mod` UB guard on a positive-literal divisor;
  `range` is a forward interval analysis (over the kernel lattice, with
  loop threshold-widening) that stamps `BoundsCheckPolicy::Elided` on
  every array index proven within `[0, N)` of a static-length receiver.
  Both are default-safe: an un-run pass keeps every guard.
- **`loop_unroll`** — combines `@vectorize` / `@unroll` user
  annotations with the heuristic detectors moved out of codegen
  (small-trip + nested, non-affine indexed read, strided scatter).
- **`loop_arena_scope`** — flags loops whose body allocates into the
  arena without leaking refs past the iteration. Codegen brackets
  the body with `axle_arena_mark` / `axle_arena_reset_to_mark`.
- **`param_abi_attrs`** / **`load_abi_attrs`** — `nonnull` / `noundef`
  stamps for parameters and field loads respectively. Single
  predicate `HirType::is_nonnull_pointer`.
- **`subclass_closure`** — per-exception transitive subclass list cached
  once on `HirProgram::subclass_closure`. Codegen's exception
  dispatch reads it in O(1) instead of recomputing per catch.
- **`thread_locality`** — per-class proof that a `Shared<T>` handle never
  crosses a `spawn` boundary (seeded from every `spawn` site's resolved
  target(s) plus every `extern "C" fn` signature — the FFI thread channel —
  then closed over the class-field graph). Stamps
  `RefcountAtomicity::Plain` on the class's `RefcountInc` / `RefcountDec`
  nodes so codegen drops the `atomicrmw` + last-drop fence for a plain
  load/add/sub/store; runs after `trait_dispatch_rows` so a `spawn` through a
  trait-typed receiver resolves to every concrete override. Empty output
  (un-run, or no `Shared<T>` in the program) keeps every class on the
  conservative atomic path.
- **`ffi_string_ownership`** — marks locals holding owned
  `AxleString` returned from `#[axle_native]` shims so codegen
  knows when to emit `axle_string_free` at function exit.
- **`escape`** (in `hir_passes/escape/`) — two-pass collector +
  promoter. Peels `Field`, `Index`, `Deref` chains; promotes
  non-escaping allocations to `alloca` (stack) or routes them to the
  per-function arena.

## Blocking checks

Run before any HIR rewrite that depends on their decisions. Diagnostics carry their span and an actionable hint; the checker collects every error in the function before returning, never bails on the first one.

- **Ownership** — `mut` / `own` parameter prefixes (+ `Shared<T>` type) drive consume / borrow tracking. Descends into the bodies of `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall` and `Defer`.
- **Exception** — every thrown / propagated exception must be listed in the enclosing `!` error set or caught (E0005); throwing a non-exception value is rejected (E0001, `throw_non_exception` / `catch_non_throwable`). The hierarchy is walked structurally via `is_exception_class()`, not against a name allowlist; the strict model (`strict_error_model`) is on by default for user code, lenient for stdlib modules.
- **Type** — assignability, nullable narrowing, bounds inference (`N < i` mirror form, `i == N` equality narrowing on `Add` / `Sub` / `Mul`).
- **Flow reachability** — unreachable-code detection, missing-return detection on non-`void` functions, try-catch exhaustiveness.

## Verification surface

Two harnesses lock the pipeline beyond the per-pass unit tests:

- **Cross-pass invariants** — `crates/2-sema/axle_sema/tests/invariants.rs`
  pins the inter-pass contracts (pass ordering, stamp presence,
  cleanup coverage — e.g. `ctor_invoking_alloc_carries_unwind_cleanup_stamp`).
  Any change to the pipeline order must keep the suite green.
- **Fuzz oracle** — `crates/axle_fuzz/fuzz_targets/fuzz_sema.rs` runs
  arbitrary source through the full pipeline and validates every `Ok`
  HIR against the structural oracle in `fuzz_targets/invariants.rs`
  (no surviving `HirType::Error`; program-wide-unique `HirNodeId`s —
  the ids the unwind-cleanup stamps key on).

## A result keyed by `HirNodeId` is coupled to every pass that rebuilds a node

Several analyses hand their answer to a later pass through a map on
`HirProgram` keyed by node id — `nonneg_values` (filled by `range`, read by
`malloc_check_downgrade`) is the clearest case. The producer converges an
interval for a node; the consumer looks that node's id up and acts.

Nothing enforces that the two are looking at the same node. Any pass in
between that **rebuilds** a sub-tree — a coercion that re-materialises its
operand, `refresh_subtree_ids` after a rewrite — hands the consumer an id
that is no longer in the map, and a lookup that misses is indistinguishable
from a fact that was never proven.

The failure mode is what makes this worth a section: the build stays green,
every test that checks *behaviour* still passes, and what is lost is an
optimisation. It surfaces only in the IR-text guards that count the emitted
compares and checked multiplies — which is why those guards exist, and why a
change to how a value is typed or lowered is run against them even when it
cannot plausibly affect codegen.

## Layer

L2. Pure. No I/O, no globals, no `process::exit`. Diagnostics returned via `Vec<SemanticError>`, never printed.

## See also

- [`../overview/pipeline.md`](../overview/pipeline.md) — sema's place in the pipeline
- [`../codegen/README.md`](../codegen/README.md) — the HIR consumer
- [`../lsp/README.md`](../lsp/README.md) — the other HIR consumer; what `for_lsp()` mode preserves and why
- [`../memory/`](../memory/) — ownership keywords + escape analysis sema stamps
- [`../errors/`](../errors/) — catalogue of E0xxx codes emitted
