# axle_hir

**Layer L1** — High-level IR: resolved, typed, ownership-annotated representation.

The HIR is what `axle_sema` produces and what `axle_codegen` consumes. **Codegen never sees the AST.**

## Why HIR (and not just AST)

- **Names resolved** — every identifier maps to a `NodeId` / `DefId`
- **Types resolved** — every expression has a `HirType` (no `TypeExpr` ambiguity)
- **Ownership classified** — every allocation has a slot class (Stack / Arena / Heap / Shared)
- **Exception flow explicit** — checked exceptions / catch shapes desugared
- **Stdlib desugared** — builtins (String, List, Future, …) materialize as `HirExprKind` variants
- **Codegen dispatch trivial** — one enum variant per IR concept, exhaustive match

## Public surface

```rust
pub struct HirProgram { /* functions, classes, type defs, indices */ }
pub struct HirFunction { /* id, sig, body, attrs, exception spec */ }

pub struct HirExpr     { /* span + ty + kind */ }
pub enum   HirExprKind {
    /* literals, vars, calls, method calls, arith / cmp / logic / bit / range,
       field, index, alloc (Heap/Stack/Arena/Shared), throw, try-catch,
       await, spawn, runtime calls, vec builtins, ... */
}
pub enum   HirStmtKind { /* Let, If, While, For, Return, Defer, Throw, Synchronized, ... */ }

pub enum   HirType        { /* Bool, I32, I64, F32, F64, Class(NodeId), Vec(...), ... */ }
pub struct ArraySize      { /* compile-time / inferred / dynamic */ }
pub struct FunctionSig    { /* params + return + exception spec */ }

pub enum ArithOp / BitOp / CmpOp / LogicOp / UnaryOp / CastKind;
pub use axle_common::{NodeId, VectorizeHint};
pub use indices::TypeIndices;

pub trait HirVisit    { fn visit_*(&mut self, node: &T); ... }
pub trait HirVisitMut { fn visit_*_mut(&mut self, node: &mut T); ... }
```

## Module map

| File                 | Role                                                          |
|----------------------|---------------------------------------------------------------|
| `program.rs`         | `HirProgram` + `HirFunction` + `HirClass`                     |
| `expr.rs`            | `HirExprKind` (all expression variants codegen dispatches on) |
| `stmt.rs`            | `HirStmtKind` (statement variants)                            |
| `ty.rs`              | `HirType` — fully-resolved types (no surface syntax)          |
| `pattern.rs`         | Resolved match patterns                                       |
| `ops.rs`             | Binary / unary operator enums                                 |
| `ids.rs`             | `NodeId`, `DefId`, `FunctionId`, etc. (newtypes)              |
| `indices.rs`         | Indexing tables for fast lookup                               |
| `naming.rs`          | LLVM-name helpers (`qualify`, `ctor_of`, `dtor_of`, …)        |
| `builtins.rs`        | Stdlib builtin shapes (String, List, Map, Future)             |
| `stdlib_metadata.rs` | `StdlibMetadata` — symbol → ABI mapping (for `AbiResolver`)   |
| `analysis.rs`        | Side-tables for analyses (escape, effect, shape)              |
| `visitor.rs`         | `HirVisit` / `HirVisitMut` traits                             |

## Invariants

- Every `HirExpr` has a resolved `HirType`
- Every `NodeId` is unique within a `HirProgram`
- Allocations are pre-classified into one of 4 slots — codegen does not reclassify
- Exception spec on each fn is normalized (computed from body + signature)
- Names follow `naming.rs` conventions — codegen never invents symbol names

## Dependencies

L1: `axle_common`, `axle_diagnostics`, `axle_ast`. External: `serde` + `bincode` (so `StdlibMetadata` round-trips
through `stdlib_meta.bin` between build-time and user-compile-time).

## See also

- `.claude/docs/sema/` — pipeline producing HIR
- `.claude/docs/codegen/` — pipeline consuming HIR
- `.claude/docs/memory/runtime/allocator-routing.md`
