# Dispatch — HIR routing and lowering contract

**What.** A dispatcher is the `match` that turns one HIR node into the lowerer
that emits its IR. Codegen has two: one for statements (`HirStmtKind`) and one
for expressions (`HirExprKind`).

**Why.** Keeping the dispatchers as pure routing tables means every decision
about *what* to emit lives in a focused lowerer, and every fact that lowerer
needs was stamped by sema beforehand (CONV-001).

**How.** The dispatcher names every variant with no wildcard arm, so a new HIR
variant breaks the build until it has a lowerer.

The two dispatchers are codegen's lowering backbone. Each is a pure `match`
router: it emits **no IR** itself, only routes each HIR variant to a focused
lowerer in a sibling module. Each is **exhaustive** by construction — no wildcard
arm, so adding an `HirExprKind` / `HirStmtKind` variant breaks codegen
compilation until it is handled.

| Page | Covers |
|---|---|
| [`dispatch/routing.md`](dispatch/routing.md) | the complete `HirStmtKind` and `HirExprKind` routing tables, builtin/libm/trait dispatch |
| [`dispatch/contract.md`](dispatch/contract.md) | CONV-002 whitelist (the two routing tables + seven declared variant unpackers), exhaustiveness invariant, CONV-001 facts read off HIR, add pattern |

| Dispatcher | Matches | Entry | Records attribution |
|---|---|---|---|
| statement | `HirStmtKind` | `stmt::dispatcher::lower_block`, which calls `lower` per statement | no |
| expression | `HirExprKind` | `cg.lower_expr`, which calls `expr::dispatcher::lower` | yes, when a recorder is live |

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
  crates/3-codegen/axle_link/src/linker.rs  (object file → executable)
```

The statement dispatcher is reached as `dispatch_stmt` from the rest of
`hir_codegen`, and the expression dispatcher as `cg.lower_expr`.
`stmt::dispatcher::lower_block` lowers the statements in order and stops at the
first terminator. A block not already terminated then lowers its trailing `result`
for its side effects, so the value is dropped on the statement path.

All facts the lowerers need are stamped on the HIR nodes by sema; no re-derivation
happens at the lowering sites (CONV-001).

## See also

- [`overview.md`](overview.md) — the 3 codegen passes
- [`state-carriers.md`](state-carriers.md) — `EmitState` the dispatchers mutate
- [`../lowering/memory.md`](../lowering/memory.md) — memory lowering (allocation, addressing, lifecycle)
- [`../types/labels.md`](../types/labels.md) — LLVM labels the lowerers use
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — the sema side of CONV-001

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Lowering attribution of statement lowerers | Not recorded: only the expression dispatcher calls `attribution::note` | `stmt/dispatcher.rs` (`lower`) |
