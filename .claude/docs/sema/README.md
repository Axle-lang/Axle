# Sema — AST → HIR + analyses

Sema transforms the AST into HIR and stamps every semantic decision (typing, ownership, exceptions, escape, effects) that codegen consumes.

## Public surface

```rust
pub fn analyze_with_opts(
    program: &axle_ast::Program,
    opts:    AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>>;
```

`AnalyzeOptions` constructors: `for_user`, `for_stdlib`, `with_stdlib(meta)`, `with_inline_trivial(bool)`.

Callers never reach into `hir_builder` — everything goes through `analyze_with_opts`. The CLI uses `for_user` / `with_stdlib`; the LSP uses `for_user().with_inline_trivial(false)` to preserve original Call shapes for hover / signature-help.

## Navigation

- [`pipeline/`](pipeline/) — 6-stage orchestration + pre-passes + config
- [`lowering/`](lowering/) — AST→HIR contract, LowerCtx, type resolution, stdlib class synthesis, int eval
- [`typing/`](typing/) — assignability, nullable narrowing, bounds analysis
- [`transforms/`](transforms/) — pre-check + post-check passes (7 files)
- [`checks/`](checks/) — blocking diagnostics (5 files)
- [`analyses/`](analyses/) — read-only fact gathering (3 files)

## Layer

L2. Pure. No I/O, no globals, no `process::exit`. Diagnostics returned via `Vec<SemanticError>`, never printed.

## See also

- [`../overview/pipeline.md`](../overview/pipeline.md) — sema's place in the pipeline
- [`../codegen/README.md`](../codegen/README.md) — the HIR consumer
- [`../memory/`](../memory/) — ownership keywords + escape analysis sema stamps
- [`../errors/`](../errors/) — catalogue of E0xxx codes emitted
