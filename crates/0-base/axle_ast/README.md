# axle_ast

**Layer L1** — Abstract syntax tree node definitions + visitor trait.

Pure data. Zero external deps (other than L1 siblings). No logic — just shapes.

## Public surface

```rust
pub struct Program        { /* items + top-level state */ }
pub enum   Expression     { Literal(...), Binary(...), Call(...), ... }
pub enum   Statement      { Let(...), If(...), Return(...), ... }
pub enum   Pattern        { Literal(...), Identifier(...), Wildcard, ... }
pub enum   ForPattern     { /* match-style binding for `for` loops */ }
pub enum   AxleType       { Named(...), Generic(...), Array(...), Function(...), Owned(...), Shared(...), Mut(...) }

// Re-exported from L1 siblings
pub use axle_common::{NodeId, VectorizeHint};
pub use axle_diagnostics::Span;

pub trait Visitor    { fn visit_*(&mut self, node: &T); ... }
pub trait VisitorMut { fn visit_*_mut(&mut self, node: &mut T); ... }
```

## Module map

| Dir / file     | Role                                                                                 |
|----------------|--------------------------------------------------------------------------------------|
| `program.rs`   | `Program` — the root, a `Vec<Declaration>` + its `Span`                              |
| `declaration/` | `Declaration` + `DeclarationKind` — `FunctionDecl`, `VariableDecl`, `StructDecl`, `ClassDecl`, `TraitDecl`, `EnumDecl`, `TypeAliasDecl`, `UseDecl`, plus `Annotation` |
| `expression/`  | `Expression` + `ExpressionKind` (literal, binary, call, member, lambda, ternary, …)  |
| `statement.rs` | `Statement` + `StatementKind` (let, if, while, for, return, throw, try, synchronized, defer) |
| `pattern.rs`   | `Pattern` variants for match arms                                                    |
| `types.rs`     | `AxleType` — surface type syntax (pre-resolution)                                    |
| `visitor/`     | the `AstVisitor` trait + its `walk_declarations` / `walk_expressions` default walks  |

## Invariants

- Every node carries a `Span`
- No semantic info — just syntactic shape (resolution happens in `axle_sema`)
- Cloneable, serializable (for snapshot tests / LSP)
- No `Box<dyn Trait>` — sum types only

## Dependencies

L1 only: `axle_common`, `axle_diagnostics`. No `serde`, no `inkwell`, no I/O.

## Consumers

- `axle_parser` — produces AST
- `axle_sema` — consumes AST, builds HIR
- `axle_lsp` — walks AST for syntactic queries

## See also

- `.claude/docs/overview/pipeline.md`
- `crates/0-base/axle_hir/` — the analyzed counterpart
