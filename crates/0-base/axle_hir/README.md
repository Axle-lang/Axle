# axle_hir

**Layer L1** — High-level IR: resolved, typed, ownership-annotated representation.

The HIR is what `axle_sema` produces and what `axle_codegen` consumes. **Codegen never sees the AST.**

## Why HIR (and not just AST)

- **Names resolved** — every identifier maps to a typed newtype id (`TypeId`,
  `FunctionId`, `LocalId`, `MethodId`, …), never a bare integer or string
- **Types resolved** — every expression has a `HirType` (no `TypeExpr` ambiguity)
- **Ownership classified** — every allocation has a slot class (Stack / Arena / Heap / Shared)
- **Exception flow explicit** — checked exceptions / catch shapes desugared
- **Stdlib desugared** — builtins (`print`, `abs`, `hash_key`, the bit-count and
  string-byte intrinsics, …) materialize as `HirExprKind` variants driven by the
  one `tables::builtins` spec table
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

pub enum   HirType        { /* Bool, I32, I64, F32, F64, User(TypeId), Vec(...), ... */ }
pub enum   ArraySize      { /* compile-time / inferred / dynamic */ }
pub struct FunctionSig    { /* params + return + exception spec */ }

pub enum ArithOp / BitOp / CmpOp / LogicOp / UnaryOp / CastKind;
pub use axle_common::VectorizeHint;
pub use query::indices::TypeIndices;

// Both traits name their node kind, not their mutability — the `&mut`
// is in the signature, never in the method name.
pub trait HirVisit    { fn visit_expr(&mut self, e: &HirExpr); ... }
pub trait HirVisitMut { fn visit_expr(&mut self, e: &mut HirExpr); ... }
```

## Module map

The HIR model, one module per domain:

| Module              | Role                                                                                        |
|---------------------|---------------------------------------------------------------------------------------------|
| `program/`          | `HirProgram` container + `HirFunction`, `HirParameter`, `HirLocal`, `HirField`, `HirTypeDef` |
| `expr/`             | `HirExpr`, `HirExprKind` and its per-family sub-enums, `HirLValue`, `HirCallTarget`, the stamped-fact enums in `signedness.rs`, and `writes.rs` — the exhaustive "what does this expression write" classification every fixed-binding analysis reads |
| `stmt/`             | `HirStmt`, `HirStmtKind`, `HirBlock`, `HirCatchClause`, `HirResourceDecl`                    |
| `ty/`               | `HirType` — fully-resolved types (no surface syntax) — plus `ArraySize`, `FunctionSig`, and the `classify` / `peel` / `tier` predicates |
| `pattern.rs`        | Resolved match patterns                                                                      |
| `ops.rs`            | Binary / unary operator enums                                                                |
| `ids.rs`            | `TypeId`, `FunctionId`, `LocalId`, `ParamId`, `MethodId`, `HirNodeId`, … (newtypes, CONV-016) |
| `naming.rs`         | HIR-internal name conventions (ctor/dtor keys, async-frame and temp labels)                  |
| `analysis.rs`       | Result shapes the sema analyses park on `HirProgram` (`PurityInfo`, `TerminationInfo`, `MemoryEffect`) |
| `stdlib_metadata/`  | The serialised stdlib-export blob (`stdlib_meta.bin`) codec and lookup table                 |

Helper bases, grouped by responsibility and re-exported at the crate root:

| Module      | Role                                                                                          |
|-------------|-----------------------------------------------------------------------------------------------|
| `visitor/`  | `HirVisit` / `HirVisitMut` + the exhaustive `walk_hir_*` defaults, and the `rewrite` variant   |
| `build/`    | HIR construction — `NodeBuilder`, subtree id refresh, `TypeId` rewriting                       |
| `query/`    | Read-only derivations over the HIR — `local_collect`, `probes`, `control_flow`, `array_fill`, `indices` (`TypeIndices`), `span_index` |
| `tables/`   | Static lookup tables — `builtins` (`BuiltinId` → spec), `primitive_methods`, `builtin_properties` |

## Invariants

- Every `HirExpr` has a resolved `HirType`
- Every `HirNodeId` is unique within a `HirProgram`
- Allocations are pre-classified into one of 4 slots — codegen does not reclassify
- Exception spec on each fn is normalized (computed from body + signature)
- Names follow `naming.rs` conventions — codegen never invents symbol names

## Dependencies

L0/L1: `axle_common`, `axle_diagnostics`, `axle_sema_kernel`. The AST is not among them — the HIR is a
self-contained representation, and the two spellings it shares with the parser (`Mutability`, the `self`
receiver name) are anchored in `axle_common`. External: `serde` + `bincode` (so `StdlibMetadata` round-trips
through `stdlib_meta.bin` between build-time and user-compile-time).

## See also

- `.claude/docs/sema/` — pipeline producing HIR
- `.claude/docs/codegen/` — pipeline consuming HIR
- `.claude/docs/memory/runtime/allocator-routing.md`
