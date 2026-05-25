# Sema — AST → HIR + analyses

Sema transforms the AST into HIR and stamps every semantic decision (typing, ownership, exceptions, escape, effects) that codegen consumes.

## Public surface

```rust
pub fn analyze_with_opts(
    program: &axle_ast::Program,
    opts:    AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>>;
```

`AnalyzeOptions` constructors / builders: `for_user`, `for_stdlib`, `with_stdlib(meta)`, `for_stdlib_with(meta)`, plus the builder-style toggles `with_inline_trivial(bool)` and `with_require_main(bool)`. The struct also carries `simd_capabilities: Option<SimdCapabilities>` — populated by the CLI from the codegen-side host scrape, defaulted to `None` in tests.

Callers never reach into `hir_builder` — everything goes through `analyze_with_opts`. The CLI uses `for_user` / `with_stdlib`; the LSP uses `for_user().with_inline_trivial(false)` to preserve original Call shapes for hover / signature-help.

## Navigation

- [`pipeline/`](pipeline/) — 6-stage orchestration + pre-passes + config
- [`lowering/`](lowering/) — AST→HIR contract, LowerCtx, type resolution, stdlib class synthesis, int eval
- [`typing/`](typing/) — assignability, nullable narrowing, bounds analysis
- [`transforms/`](transforms/) — pre-check + post-check passes (`const_fold`, `peephole`, `abs_idiom`, `array_idioms`, `escape/`, `inline_trivial/`, `dce`, `strength_reduce`, `uninit_alloc/`, `monotonic_break/`, `slot_class/`, `drop_insertion`, plus the `pipeline.rs` driver)
- [`checks/`](checks/) — blocking diagnostics: `ownership/`, `exception_check`, `return_type`, `flow/` (reachability + non-bool condition), `double_await`, `closeable_check`, `range_check`, `main_present`, `unsupported_features`
- [`analyses/`](analyses/) — read-only fact gathering: `may_throw`, `tail_call`, `purity`, `termination`, `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `param_abi_attrs`, `inline_decision`, `ffi_string_ownership`

## `hir_builder/` internal layout

The single-pass HIR builder is the heart of sema. Its submodules:

| Sub-dir | Role |
|---|---|
| `mod.rs` | `build_with_ctx` orchestrator — drives the 6 stages |
| `analysis/` | Post-check read-only analyses: `may_throw`, `tail_call`, `purity`, `termination`, `arena_usage`, `ctor_init`, `loop_shape` (stamps `has_outer_continue` on for-of / for-in), `main_signature` (promotes `fn main(): void` to `: i32`), `param_abi_attrs` (stamps `ParamAbiAttrs` with `nonnull` / `noundef` for codegen), `inline_decision`, `ffi_string_ownership` (marks `AxleString` returns from `#[axle_native]` shims owned-by-caller so codegen knows when to emit `axle_string_free`) |
| `bounds/` | Array / string length checks + bounds inference (`N < i` mirror, `i == N` narrowing) |
| `checks/` | Blocking walkers: `ownership/` (with `flow/`), `exception_check`, `return_type`, `flow/` (reachability + non-bool condition), `double_await`, `main_present`, `range_check`, `unsupported_features`, `closeable_check` (E0511 — `Closeable` local without `close()`) |
| `ctx/` | Semantic context — scope, type tables, symbol resolution |
| `expr/`, `stmt/`, `function/` | Phase-specific visitor specialisations |
| `passes/` | Pre-passes that allocate ids before lowering: `preregister_ids`, `preregister_signatures`, `lower_decls` |
| `transforms/` | Pre-check and post-check HIR rewrites (const-fold, escape promote, slot-class, peephole, …) |
| `type_def/`, `types/` | User-type registration + HirType resolution helpers |
| `stdlib_class/` | Stdlib class resolution (factories, method bodies live in `axle_stdlib/axle/*.axle`) |
| `int_eval/`, `scope.rs`, `tables.rs`, `synthesis.rs`, `declaration_visitor.rs`, `null_propagate.rs`, `null_scope.rs`, `util/` | Helpers |

Entry-point flavours of `AnalyzeOptions`:
- `for_user` — standard, no stdlib metadata wired (tests / early bring-up).
- `for_stdlib` — building stdlib modules themselves; relaxes `E0014` for implicit exception classes; flips `require_main` off.
- `with_stdlib(meta)` — user program against an externally-supplied stdlib (production CLI / LSP path after `OnceLock` deserialisation).
- `for_stdlib_with(meta)` — stdlib `.axle` source compiled against externally-supplied metadata (e.g. when stdlib classes extend types declared in `axle_runtime/axle/lang.axle`).

## Read-only analyses

These run after the blocking checks. Their results are stamped on the HIR and consumed by codegen and later passes:

- **`may_throw`** — transitive throw set per function, computed by fixpoint on the inverse call-graph.
- **`tail_call`** — detects self-tail-recursion candidates.
- **`purity`** — classifies pure functions and per-function memory effects. Gates the `readnone` / `readonly` / `writeonly` LLVM attributes plus `nofree` / `nosync`.
- **`termination`** — recognises divergent shapes (`while (true)` without break, `Return`, `Throw`, all-arms-terminating `Switch` / `TryCatch`) so `reachable_return` is accurate.
- **`escape`** (in `transforms/escape/`) — two-pass collector + promoter. Peels `Field`, `Index` and `Deref` chains; promotes non-escaping allocations to `alloca` (stack) or routes them to the per-function arena.

## Blocking checks

Run before any HIR rewrite that depends on their decisions. Diagnostics carry their span and an actionable hint; the checker collects every error in the function before returning, never bails on the first one.

- **Ownership** — `mut` / `own` parameter prefixes (+ `Shared<T>` type) drive consume / borrow tracking. Descends into the bodies of `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall` and `Defer`.
- **Exception** — checked-vs-unchecked distinction; `throws` clause matching; throwing a non-`Throwable` is rejected. The hierarchy is walked via `is_exception_class()`, not against a name allowlist.
- **Type** — assignability, nullable narrowing, bounds inference (`N < i` mirror form, `i == N` equality narrowing on `Add` / `Sub` / `Mul`).
- **Flow reachability** — unreachable-code detection, missing-return detection on non-`void` functions, switch / try-catch exhaustiveness.

## Layer

L2. Pure. No I/O, no globals, no `process::exit`. Diagnostics returned via `Vec<SemanticError>`, never printed.

## See also

- [`../overview/pipeline.md`](../overview/pipeline.md) — sema's place in the pipeline
- [`../codegen/README.md`](../codegen/README.md) — the HIR consumer
- [`../memory/`](../memory/) — ownership keywords + escape analysis sema stamps
- [`../errors/`](../errors/) — catalogue of E0xxx codes emitted
