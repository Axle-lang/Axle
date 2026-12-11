# axle_sema_testkit

**Contributor-only.** The fixture harness the semantic-analysis crates test
through.

Depends on `axle_hir_core`, `axle_hir`, `axle_hir_exports`, `axle_lexer`, `axle_parser`, `axle_sema`, `axle_stdlib`,
`axle_runtime`. Taken as a **dev-dependency** only, by `axle_sema` and the
crates below it.

## Why it is a crate

A pass tested on hand-built HIR is tested against a model of the lowering. The
crates below `axle_sema` cannot call the pipeline they are a part of, so the
harness that runs it sits above all of them and they reach it through a test
edge.

## What it holds

| Item | Gives |
|---|---|
| `analyze_code` and its variants | the analysed program of a source fixture, or its diagnostics |
| `stdlib_metadata` | the shipped stdlib and runtime metadata, decoded once |
| `user_fn`, `count_stmts`, `FreeArrays` | what a test reads off the analysed program |

A helper belongs here when tests of two crates use it. It exchanges only types
those crates share: `HirProgram`, `SemanticError`, `Transform`.
