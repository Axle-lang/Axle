# Sema — AST → HIR + analyses

Sema transforms the AST into HIR and stamps every semantic decision (typing, ownership, exceptions, escape, effects) that codegen consumes.

## Public surface

```rust
pub fn analyze_with_opts(
    program: &axle_ast::Program,
    opts:    AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>>;
```

`AnalyzeOptions` constructors / builders: `for_user`, `for_stdlib`, `with_stdlib(meta)`, `for_stdlib_with(meta)`, `for_lsp(meta)`, plus the builder-style toggles `with_inline_trivial(bool)` and `with_require_main(bool)`. The struct also carries `simd_capabilities: Option<SimdCapabilities>` — populated by the CLI from the codegen-side host scrape, defaulted to `None` in tests.

Callers never reach into `hir_builder` — everything goes through `analyze_with_opts`. The CLI uses `for_user` / `with_stdlib`; the LSP uses `for_lsp(meta)` — the named preset that sets `inline_trivial = false` (preserving original Call shapes hover / signature-help / goto-def need) and `require_main = false` (so `main`-less snippets don't flood diagnostics). The `inline_trivial = false` signal routes the orchestrator to `PipelineConfig::for_lsp()`.

## Navigation

- [`pipeline/`](pipeline/) — 6-stage orchestration + pre-passes + config
- [`lowering/`](lowering/) — AST→HIR contract, LowerCtx, type resolution, stdlib class synthesis, int eval
- [`typing/`](typing/) — assignability, nullable narrowing, bounds analysis
- [`transforms/`](transforms/) — pre-check + post-check passes (`const_fold`, `peephole`, `abs_idiom`, `array_idioms`, `escape/`, `inline_trivial/`, `self_tail_call/`, `strength_reduce`, `licm/`, `cse`, `dce`, `uninit_alloc/`, `monotonic_break/`, `auto_vectorize/`, `slot_class/`, plus the check-interleaved `refcount_balance`, `drop_insertion/`, `return_widening`, and the `pipeline.rs` driver)
- [`checks/`](checks/) — blocking diagnostics: `ownership/` (incl. the [`borrow_escape`](checks/borrow-escape.md) rule, E0513), `exception_check`, `return_type`, `flow/` (reachability + non-bool condition), `double_await`, `closeable_check`, `range_check`, the [`abstract_methods`](checks/abstract-classes.md) contract (E0023/E0024/E0025), `main_present`, `unsupported_features`, plus the inline raw-pointer [`unsafe` gate](checks/unsafe-gate.md) (E0707 — raised in `hir_builder` lowering, not a separate `hir_checks` pass)
- [`analyses/`](analyses/) — read-only fact gathering, grouped thematically:
  - [`effects.md`](analyses/effects.md) — `may_throw`, `purity`, `termination`
  - [`shape.md`](analyses/shape.md) — `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`
  - [`tail-call-inline.md`](analyses/tail-call-inline.md) — `tail_call`, `inline_decision`
  - [`lowering-stamps.md`](analyses/lowering-stamps.md) — `alloc_routing`, `index_signedness`, `loop_unroll`, `loop_arena_scope`, `param_abi_attrs`, `load_abi_attrs`, `call_effects`, `subclass_closure`, `ffi_string_ownership`

## Crate layout (`crates/axle_sema/src/`)

Sema is organised as four sibling top-level modules — the heavy AST→HIR
builder, plus three thematic post-build groupings, so each surface
(analyses / checks / passes) has its own pub directory.

| Sub-dir | Role |
|---|---|
| `hir_builder/` | The AST→HIR builder itself: `mod.rs` (`build_with_ctx`, a one-line delegator to `SemaPipeline::new(ast, ctx).run()`) + `pipeline/` (`orchestrate.rs` = `SemaPipeline` named-stage driver, `checks_run.rs` = the `CheckRegistry` blocking-check sequence), `ctx/`, `expr/`, `stmt/`, `function/`, `passes/` (pre-passes: `preregister_ids`, `preregister_signatures`, `field_layouts`, `lower_declarations`), `type_def/`, `types/`, `stdlib_class/`, `bounds/`, `int_eval/`, `scope.rs`, `tables.rs`, `synthesis.rs`, `declaration_visitor.rs`, `null_propagate.rs`, `null_scope.rs`, `util/`. |
| `hir_checks/` | Blocking diagnostics: `ownership/` (with `flow/`), `exception_check`, `return_type`, `flow/` (reachability + non-bool condition), `double_await`, `main_present`, `range_check`, `unsupported_features`, `closeable_check` (E0511 — `Closeable` local without `close()`), `abstract_methods` (E0023/E0024/E0025 — the `abstract` contract). |
| `hir_passes/` | HIR rewrites. The pre-check / post-check ones are driven by `hir_passes::pipeline::{run_pre_check, run_post_check}`: `const_fold`, `peephole`, `abs_idiom`, `array_idioms`, `escape/`, `inline_trivial/`, `self_tail_call/`, `strength_reduce`, `licm/`, `cse`, `dce`, `uninit_alloc/`, `monotonic_break/`, `auto_vectorize/`, `slot_class/`. The check-interleaved transforms (`refcount_balance`, `drop_insertion/`, `return_widening`) are invoked from the `CheckRegistry`. |
| `hir_analyses/` | Read-only post-check stamps driven by `hir_analyses::run_all`: `may_throw`, `tail_call`, `call_effects`, `purity`, `termination`, `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `param_abi_attrs`, `load_abi_attrs`, `inline_decision`, `ffi_string_ownership`, `alloc_routing/`, `index_signedness/`, `loop_unroll/`, `loop_arena_scope`, `subclass_closure`. Each pass flips its bit on `HirProgram::analyses_run` so `assert_analyses_ran` (debug build) catches any pass that didn't execute before codegen consumed the program. |
| `assignability/`, `typing/`, `pretty/`, `error/` | Supporting modules — assignability rules, nullable narrowing helpers, HIR pretty-printer, named diagnostic factories. |

Entry-point flavours of `AnalyzeOptions`:
- `for_user` — standard, no stdlib metadata wired (tests / early bring-up).
- `for_stdlib` — building stdlib modules themselves; relaxes `E0014` for implicit exception classes; flips `require_main` off.
- `with_stdlib(meta)` — user program against an externally-supplied stdlib (production CLI / LSP path after `OnceLock` deserialisation).
- `for_stdlib_with(meta)` — stdlib `.axle` source compiled against externally-supplied metadata (e.g. when stdlib classes extend types declared in `axle_runtime/axle/lang.axle`).
- `for_lsp(meta)` — editor preset: `with_stdlib(meta)` with `inline_trivial` and `require_main` off, so the orchestrator selects `PipelineConfig::for_lsp()` and IDE queries see the user's original expression shapes.

## Read-only analyses

These run after the blocking checks via `hir_analyses::run_all` (a single
driver that owns the invocation order and flips one `analyses_run` bit
per pass for the `assert_analyses_ran` debug invariant). Their results
are stamped on the HIR and consumed by codegen and later passes :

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
- **`index_signedness`** — stamps `idx_signedness` / `range_signedness`
  + the per-local `known_nonneg` flag. Drives `zext` vs `sext` and
  `ULT` vs `SLT`.
- **`loop_unroll`** — combines `@vectorize` / `@unroll` user
  annotations with the heuristic detectors moved out of codegen
  (small-trip + nested, non-affine indexed read, strided scatter).
- **`loop_arena_scope`** — flags loops whose body allocates into the
  arena without leaking refs past the iteration. Codegen brackets
  the body with `axle_arena_mark` / `axle_arena_reset_to_mark`.
- **`param_abi_attrs`** / **`load_abi_attrs`** — `nonnull` / `noundef`
  stamps for parameters and field loads respectively. Single
  predicate `HirType::is_nonnull_pointer`.
- **`subclass_closure`** — per-class transitive extends list cached
  once on `HirProgram::subclass_closure`. Codegen's exception
  dispatch reads it in O(1) instead of recomputing per catch.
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
- **Exception** — checked-vs-unchecked distinction; `throws` clause matching; throwing a non-`Throwable` is rejected. The hierarchy is walked via `is_exception_class()`, not against a name allowlist.
- **Type** — assignability, nullable narrowing, bounds inference (`N < i` mirror form, `i == N` equality narrowing on `Add` / `Sub` / `Mul`).
- **Flow reachability** — unreachable-code detection, missing-return detection on non-`void` functions, try-catch exhaustiveness.

## Verification surface

Two harnesses lock the pipeline beyond the per-pass unit tests:

- **Cross-pass invariants** — `crates/axle_sema/tests/invariants.rs`
  pins the inter-pass contracts (pass ordering, stamp presence,
  cleanup coverage — e.g. `ctor_invoking_alloc_carries_unwind_cleanup_stamp`).
  Any change to the pipeline order must keep the suite green.
- **Fuzz oracle** — `crates/axle_fuzz/fuzz_targets/fuzz_sema.rs` runs
  arbitrary source through the full pipeline and validates every `Ok`
  HIR against the structural oracle in `fuzz_targets/invariants.rs`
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
