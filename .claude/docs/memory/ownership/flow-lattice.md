# Flow lattice — E0501 to E0508

Dataflow analysis catching use-after-move, double-move, and ownership-flow patterns. Replaces the retired counter-based E0280 with a branch-aware, fixpoint walker.

## Where it lives

`crates/axle_sema/src/hir_builder/checks/ownership/flow/` — fixpoint walker over `BindingKey` states.

## The lattice

Each binding is in one of these states at every program point:

```
   ┌───────────┐
   │   Init    │  (just bound)
   └─────┬─────┘
         │
   ┌─────▼─────┐
   │   Live    │  (usable, owns)
   └─────┬─────┘
    move │
   ┌─────▼─────┐
   │  Moved    │  (consumed, no longer usable)
   └─────┬─────┘
   moved │
   ┌─────▼─────┐  (second move = E0502)
   │  Error    │
   └───────────┘
```

It's branch-aware: a binding can be `Moved` on one branch and `Live` on the other. At the join point, the state must be consistent — otherwise E0506.

## Codes E0501 to E0508

| Code | Trigger |
|---|---|
| E0501 | Use after move on a path |
| E0502 | Double move on a path |
| E0503 | Move out of a borrow (forbidden) |
| E0504 | Move out of a field via a `mut` borrow (subtle) |
| E0505 | Closure capture move while caller still needs the binding |
| E0506 | Inconsistent states at join |
| E0507 | Move from a destructor (cycle) |
| E0508 | Self-reference cycle detected |

(Actual list may vary — [`../../errors/catalogue.md`](../../errors/catalogue.md) is the source of truth.)

## Why a dedicated walker (and what E0280 used to do)

E0280 was an earlier counter-based check: an `own` parameter referenced > 1 time in the body. Cheap, but it misses every flow-sensitive pattern below — and would also miss valid programs that move on one branch but not the other. It has been retired in favour of this walker; the code remains as a legacy alias on E0501 so older diagnostics still resolve. Cases the counter never caught:

- Moves hidden behind a diverging `if/else` (move in branch A, not in B, then use after merge)
- Moves through loops (move in iter k, use in iter k+1)
- Partial-move patterns on structs (move one field, use another)
- Closure captures that move a binding still needed after

The flow walker does fixpoint on the lattice state at each BB until convergence. More expensive but much more precise.

## Current limits

- **Branch-aware** but **not value-aware**: doesn't reason on condition values.
- No region inference (Rust-style lifetimes) — we don't track how long a reference stays valid after a borrow.
- Tracking on loops with in-scope rebinding sometimes produces false positives — tracked in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md).

## See also

- [`keywords.md`](keywords.md) — `own` / `mut` prefixes and the `Shared<T>` type that trigger these analyses
- [`../../sema/checks/ownership.md`](../../sema/checks/ownership.md) — the walker's place in the sema pipeline
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0501-E0508 detail
