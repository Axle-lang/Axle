# axle_sema

**Layer L2** — `&axle_ast::Program` → `axle_hir::HirProgram` + diagnostics.

Six-stage pipeline that **resolves**, **types**, **transforms**, **checks**, and **analyzes** the AST into a HIR ready
for codegen.

## Public surface

```rust
pub fn analyze_with_opts(program: &Program, opts: AnalyzeOptions<'_>)
    -> SemanticResult<HirProgram>;                              // single translation unit
pub fn analyze_workspace(crates: &[CrateInput<'_>], opts: AnalyzeOptions<'_>)
    -> SemanticResult<HirProgram>;                             // multi-crate workspace

pub type SemanticResult<T> = Result<T, Vec<SemanticError>>;

pub struct AnalyzeOptions<'a> { /* stdlib metadata + transforms toggles */ }
impl<'a> AnalyzeOptions<'a> {
    pub fn for_user() -> Self;                                  // standard CLI/codegen path
    pub fn for_stdlib() -> Self;                                // compiling a stdlib .axle source
    pub fn with_stdlib(meta: &'a StdlibMetadata) -> Self;       // feed the deserialised meta blob
    pub fn for_stdlib_with(meta: &'a StdlibMetadata) -> Self;
    pub fn for_lsp(meta: &'a StdlibMetadata) -> Self;           // LSP preset (inline_trivial off)
    pub fn with_inline_trivial(self, enabled: bool) -> Self;
}

pub enum SemanticError { /* the whole E0xxx catalogue, named factories only — no inline format! */ }
```

## Pipeline (six stages)

```
1. Stdlib synth         — preregister builtin classes (String, List, Future, …)
2. Pre-passes           — preregister IDs/signatures, lower declarations, freeze
3. Pre-check transforms — int_eval, monotonic_break, structural cleanups
4. Blocking checks      — ownership, exception/return, flow, range, unsupported gates
5. Post-check transforms— arithmetic folds, array idioms, escape→stack promotion
6. Analyses             — effects (may_throw / purity), tail-call / inline, shape
```

See `.claude/docs/sema/pipeline/overview.md` for the full ordering rationale.

## Module map

| Dir / file                                           | Role                                                                            |
|------------------------------------------------------|---------------------------------------------------------------------------------|
| `hir_builder/mod.rs`                                 | Pipeline orchestrator + `AnalyzeOptions`                                        |
| `hir_builder/ctx/`                                   | `LowerCtx` state + RAII scope guards                                            |
| `hir_builder/scope.rs` + `tables.rs`                 | Scope env + ID tables                                                           |
| `hir_builder/passes/`                                | Pre-passes (id/sig preregistration, decl lowering, freeze)                      |
| `hir_builder/declaration_visitor.rs` + `type_def/` | Declaration walker + per-type-def slots                                         |
| `hir_builder/expr/`                                  | AST→HIR expression lowering                                                     |
| `hir_builder/stmt/`                                  | AST→HIR statement lowering                                                      |
| `hir_builder/types/`                                 | Type expression resolution + IdTable lookup                                     |
| `hir_builder/function/`                              | Function signature & body lowering                                              |
| `hir_builder/int_eval/`                              | Compile-time integer evaluation (consts, array sizes)                           |
| `hir_builder/stdlib_class/`                          | Builtin class shape synthesis                                                   |
| `hir_builder/bounds/`                                | bounds infer + propagate (feeds `!range` metadata)                              |
| `hir_builder/null_propagate.rs` + `null_scope.rs`    | Nullable-narrowing flow tracking                                                |
| `hir_builder/util/`                                  | Shared helpers (no business logic)                                              |
| `hir_passes/`                                        | Pre-check + post-check HIR rewrites (folds, idioms, escape→stack, DCE)          |
| `hir_checks/`                                        | Ownership / exception / flow / range / unsupported gates                        |
| `hir_analyses/`                                      | Stamping passes: effects, tail-call/inline, shape, index-signedness            |
| `assignability/`                                     | Coercion + numeric promotion rules                                              |
| `error/`                                             | `SemanticError` + `msg/` (centralized strings — no inline `format!`)            |
| `pretty/`                                            | HIR pretty-printer + `pretty_type` for diagnostics                             |
| `tests/`                                             | Integration tests (compile_pass / compile_fail)                                 |

## Invariants

- No panics — every failure is a `SemanticError` with a span and a hint
- Error *message strings* live in `error/msg/` — no multi-line `format!` at diagnostic sites
- Pre-check transforms never produce HIR that would fail a later check
- Post-check transforms never introduce new diagnostics (only optimize)
- `analyze` is pure — same input always yields the same HIR + diagnostic set

## Dependencies

L1: `axle_common`, `axle_diagnostics`, `axle_ast`, `axle_hir`.

## Tests

```bash
cargo test -p axle_sema
```

Fixtures: `tests/samples/compile_pass/`, `tests/samples/compile_fail/`. Every E-code has at least one failing fixture.

## See also

- `.claude/docs/sema/` — full per-stage spec
- `.claude/docs/errors/catalogue.md` — E-code reference
- `crates/3-codegen/axle_codegen/` — consumer of `HirProgram`
