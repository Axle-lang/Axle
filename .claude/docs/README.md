# Axle — documentation

Internal compiler specs. Not an index of the whole project — per-crate
"what is this crate" docs live in each crate's `README.md`.

## Recommended reading order

1. **`overview/philosophy.md`** — language philosophy (no-GC, no-borrow-checker, Kotlin-like readability)
2. **`overview/pipeline.md`** — how AST → HIR → LLVM fits together
3. **`overview/crate-layout.md`** — the 20 crates and the L0-L4 layering rules
4. **`overview/kernels.md`** — the two L0 kernels (pass scheduler, fixpoint / interval domain, guarded IR builder)
5. **`north-star.md`** — the coherent target surface (trait / `=>` / bounds / `match type` / `dyn` / `@derive`) and what is shipped vs design-only
6. **`language.md`** — the shipped user surface in detail

## Areas

| Area | Contents |
|---|---|
| [`overview/`](overview/) | Philosophy + pipeline + layering + L0 kernels |
| [`memory/`](memory/) | Memory model: 4 tiers, ownership, escape analysis (flagship) |
| [`concurrency/`](concurrency/) | Two worlds (threads + coroutines), event loop, handle space, IO reactor |
| [`sema/`](sema/) | Sema internals: pipeline, transforms, checks, analyses |
| [`codegen/`](codegen/) | LLVM codegen: lowering, optimization, binary emission |
| [`lsp/`](lsp/) | Language Server Protocol: capabilities, semantic tokens, completion, identifier spans, VS Code extension |
| [`fmt/`](fmt/) | Source formatter (`axle_fmt`): Wadler/Prettier-style pretty-printer, stops at the parser |
| [`simd/`](simd/) | SIMD types + auto-vectorize (PARTIAL) |
| [`gpu/`](gpu/) | GPU compute (SPEC ONLY) |
| [`errors/`](errors/) | Error code catalogue + style guide |
| [`runtime/`](runtime/) | libaxle_runtime contract (console, lang, …) |
| [`stdlib/`](stdlib/) | Per-module stdlib specs (collections, io, net, …) |
| [`language.md`](language.md) | User-facing language spec |

## Status convention

Every file describing a not-yet-fully-shipped feature carries a
`> **STATUS** : SPEC ONLY` or `> **STATUS** : PARTIAL — …` header.
Files without a marker describe production code.

## Per-crate docs

The workspace has 20 crates (a 21st, `axle_fuzz`, is a nightly-only
`cargo-fuzz` target kept outside the workspace). Each crate carries its
own README :

| Crate | README |
|---|---|
| `axle_common` | `crates/axle_common/README.md` |
| `axle_diagnostics` | `crates/axle_diagnostics/README.md` |
| `axle_lexer` | `crates/axle_lexer/README.md` |
| `axle_parser` | `crates/axle_parser/README.md` |
| `axle_ast` | `crates/axle_ast/README.md` |
| `axle_hir` | `crates/axle_hir/README.md` |
| `axle_sema_kernel` | `crates/axle_sema_kernel/README.md` |
| `axle_sema` | `crates/axle_sema/README.md` |
| `axle_project` | `crates/axle_project/README.md` |
| `axle_fmt` | — (see [`fmt/README.md`](fmt/README.md)) |
| `axle_codegen_kernel` | `crates/axle_codegen_kernel/README.md` |
| `axle_codegen` | `crates/axle_codegen/README.md` |
| `axle_runtime` | `crates/axle_runtime/README.md` |
| `axle_stdlib` | `crates/axle_stdlib/README.md` |
| `axle_stdlib_macros` | `crates/axle_stdlib_macros/README.md` |
| `axle_cli` | `crates/axle_cli/README.md` |
| `axle_lsp` | `crates/axle_lsp/README.md` |
| `axle_bench` | `crates/axle_bench/README.md` |
| `axle_doc` | `crates/axle_doc/README.md` |
| `axle_mcp` | `crates/axle_mcp/README.md` |
| `axle_fuzz` | `crates/axle_fuzz/README.md` |
