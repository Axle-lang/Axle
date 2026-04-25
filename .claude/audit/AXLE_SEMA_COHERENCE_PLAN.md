# axle_sema — Coherence Constraints

> **Status: COMPLETED.** All five proposed steps (P-01 … P-05) landed.
> The original "findings + proposed re-architecture + execution order"
> structure has been trimmed; only the constraints that still apply
> to future work on the crate remain below.

## Layout invariants (preserved going forward)

- `src/types.rs` does **not** exist at the crate root — there is
  exactly one `types.rs`, in `hir_builder/`.
- Control-flow validity walkers live in `hir_builder/flow.rs`
  (`BoolConditionChecker`, `BreakContinueChecker`, `BareReturnChecker`,
  reachability helpers). The return-type rule lives in
  `hir_builder/return_type.rs`. Don't recombine them under a name
  like `type_check.rs`.
- `RegisterVisitor` / `SignatureVisitor` / `LowerVisitor` live in
  `hir_builder/passes.rs`. `mod.rs` is reserved for entry points
  (`build_hir_*`), `AnalyzeOptions`, and helpers.
- `NamingCache` (in `ctx.rs`) keeps its two-section layout:
  - "Name → Id resolution" (pre-pass, read throughout)
  - "Semantic shape tables" (populated during lowering)

  When you add a field, place it in the right block.
- `spawn` lowering lives in `expr/access.rs` next to `await_expr` —
  not in `pointer_ops.rs`. The two are halves of the concurrency
  expression surface.
- `Cargo.toml` of `axle_sema` depends on `axle_ast`, `axle_common`,
  `axle_hir` only. No upstream (codegen, runtime, CLI) imports.

## Non-goals (still apply)

- **Don't split `expr/calls.rs`.** Function-call and method-call
  resolution share `check_call_signature`, `resolve_return_type`,
  and the builtin lookup. Splitting would force duplication.
- **Don't split `stdlib_class.rs`.** It's a single-purpose synthesis
  pass for stdlib FFI stubs. The fragments would be meaningless
  without each other.
- **Don't split `SemaCtx` into two structs.** `save_function_state` /
  `restore_function_state` need both clusters on the same value to
  mutate atomically. Two `&mut` references would impose churn for
  marginal gain.
- **Don't reorganise `expr/` further.** The 22 files are
  one-concern-per-file at reasonable sizes (50–361 lines).
  `allocation.rs` and `access.rs` are the two largest; both are
  cohesive.
- **Don't change public API signatures.** `analyze`,
  `analyze_with_stdlib`, `analyze_stdlib_module`,
  `analyze_with_opts`, `SemanticError`, `ErrorCode`, `HirProgram`,
  `NodeId`, `SpanIndex`, `AnalyzeOptions` are stable surface.
