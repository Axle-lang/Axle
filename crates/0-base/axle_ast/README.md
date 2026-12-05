# axle_ast

The shape of what was written, before anything has been decided about it.

Node definitions and the visitor trait. No resolution, no types, no
inference — a `Call` here knows the name that was typed, not which function it
reaches. That question belongs to [`axle_sema`](../../2-sema/axle_sema/), and
keeping it out is what lets the parser, the formatter and the LSP's syntactic
queries share one tree without each dragging in an analysis.

## What is here

`program.rs` is the root — declarations and their spans. Below it, one file per
syntactic family: `declaration/` (functions, variables, structs, classes,
traits, enums, aliases, `use`, annotations), `expression/`, `statement.rs`,
`pattern.rs` for match arms, and `types.rs` for surface type syntax as written
rather than as resolved.

`expression/operators.rs` is the one table of operator spellings
(`BinaryOp::symbol`, `UnaryOp::symbol`) and left binding powers
(`BinaryOp::binding_power`, `PREFIX_BINDING_POWER`, `MEMBER_BINDING_POWER`) a
printer reads to rebuild the parentheses the AST drops. `axle_parser`'s
token-keyed `infix_binding_power` is its twin: this crate cannot reach it, so
their agreement is held by a test on the parser side.

`visitor/` holds `AstVisitor` and its exhaustive default walks. Both are
exhaustive on purpose: adding a node variant breaks every walker until it is
handled, which is the only mechanism that keeps a new syntax from being silently
skipped by a pass that predates it.

## Invariants

- **Every node carries a `Span`.** A node with no position is a diagnostic that
  cannot point anywhere.
- **Syntax only.** No semantic field, no resolved reference, no inferred type.
- **Sum types, never `Box<dyn Trait>`.** A closed set is what makes the visitors
  exhaustive and the matches checkable.
- Cloneable, so a snapshot test and the LSP can hold a tree while another is
  built.

## See also

- [`docs/internal/overview/pipeline.md`](../../../docs/internal/overview/pipeline.md) — where the AST sits, and what the next stage does to it
- [`axle_hir`](../axle_hir/) — the analysed counterpart, and the one codegen reads
