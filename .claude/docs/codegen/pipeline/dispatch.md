# Dispatch — HIR routing and lowering contract

The two dispatchers are codegen's lowering backbone. Each is a pure `match`
router: it emits **no IR** itself, only routes each HIR variant to a focused
lowerer in a sibling module. Each is **exhaustive** by construction — no wildcard
arm, so adding an `HirExprKind` / `HirStmtKind` variant breaks codegen
compilation until it is handled.

| Page | Covers |
|---|---|
| [`dispatch/routing.md`](dispatch/routing.md) | the complete `HirStmtKind` and `HirExprKind` routing tables, builtin/libm/trait dispatch |
| [`dispatch/contract.md`](dispatch/contract.md) | CONV-002 whitelist (the two routing tables + seven declared variant unpackers), exhaustiveness invariant, CONV-001 facts read off HIR, add pattern |

## Dispatch flow

```
HirProgram (immutable, sema-stamped)
        │
        ├─ functions::emit_body (pass 3)
        │       │
        │       ├─ stmt::dispatcher::lower_block
        │       │       │  walks block.stmts in source order
        │       │       ▼
        │   ┌──────────── stmt::dispatcher::lower ────────────┐
        │   │ match &stmt.kind { HirStmtKind::… => lower }     │
        │   └──────────────────────┬──────────────────────────┘
        │                          │ routing to focused lowerer
        │                          ▼
        │           stmt-specific lowering (if_stmt, loops, …)
        │                          │
        │           expression statements / trailing result
        │                          ▼
        │   ┌──────────── expr::dispatcher::lower ────────────┐
        │   │ match &expr.kind { HirExprKind::… => lower }     │
        │   └──────────────────────┬──────────────────────────┘
        │                          ▼
        │       expr-specific lowering (ops / mem / aggregates / …)
        │                          ▼
        │                     LLVM IR
        ▼
  lld-link output
```

All facts the lowerers need are stamped on the HIR nodes by sema; no re-derivation
happens at the lowering sites (CONV-001).

## See also

- [`overview.md`](overview.md) — the 3 codegen passes
- [`state-carriers.md`](state-carriers.md) — `EmitState` the dispatchers mutate
- [`../lowering/memory.md`](../lowering/memory.md) — memory lowering (allocation, addressing, lifecycle)
- [`../types/labels.md`](../types/labels.md) — LLVM labels the lowerers use
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — the sema side of CONV-001
