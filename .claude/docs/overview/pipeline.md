# Compilation pipeline

```
.axle source
   │
   ▼
[L2] axle_lexer        : &str → Vec<SpannedToken>
   │
   ▼
[L2] axle_parser       : Vec<SpannedToken> → Program (AST)
   │
   ▼
[L2] axle_sema         : &Program → HirProgram
                         (typing + ownership + exceptions + escape
                          + transforms + checks + analyses)
   │
   ▼
[L3] axle_codegen      : &HirProgram → object file → executable
                         linked against libaxle_runtime.a + libaxle_stdlib.a
                         via lld (subprocess)
```

Orchestrated by [`axle_cli::pipeline`](../../crates/axle_cli/README.md).

## Key points

- **HIR is the only codegen path.** The old AST → codegen + `TypedProgram` path is retired. `axle_codegen` has zero `axle_ast` dependency.
- **Exceptions, strings, generics are not distinct phases.** They are `HirExprKind` / `HirStmtKind` consumed by `axle_codegen::hir_codegen::*`.
- **Sema is pure (L2).** No I/O, no globals, no `process::exit`. Diagnostics are returned (`Result<HirProgram, Vec<SemanticError>>`).
- **Codegen is exhaustive.** The expr/stmt dispatchers have no wildcard arms. Adding a HIR variant breaks codegen compilation until handled.

## Stages

1. **Lexer** — `logos`, longest-match, escape sequences, doc-comments preserved. See `crates/axle_lexer/README.md`.
2. **Parser** — recursive descent for decls/stmts/types, Pratt for expressions. Multi-level error recovery (accumulator + sync + speculation). See `crates/axle_parser/README.md`.
3. **Sema** — 6 stages: stdlib synthesis → pre-passes (preregister + lower) → pre-check transforms → blocking checks → post-check transforms → read-only analyses. See [`../sema/pipeline/overview.md`](../sema/pipeline/overview.md).
4. **Codegen** — 3 passes: declare types → declare functions → emit bodies. See [`../codegen/pipeline/overview.md`](../codegen/pipeline/overview.md).
5. **Binary emission** — `TargetMachine::write_to_file` then `lld` subprocess. See [`../codegen/binary/`](../codegen/binary/).

## See also

- [`philosophy.md`](philosophy.md) — why this pipeline
- [`crate-layout.md`](crate-layout.md) — which crate does what
