# Flow lattice — E0501 to E0508

Dataflow analysis catching use-after-move, double-move, refcount imbalance, and ownership-flow patterns. Branch-aware fixpoint walker over a typed binding lattice.

## Where it lives

`crates/axle_sema/src/hir_builder/checks/ownership/flow/` — fixpoint walker over `BindingKey` states.

## The lattice

Each binding holds one of these states at every program point :

```
                  ┌───────────────────────────────┐
                  │              Live             │   (entry state for declared bindings)
                  └──┬───────────┬───────────┬────┘
                     │           │           │
              ┌──────▼─┐   ┌─────▼─────┐  ┌──▼──────────┐
              │LiveOwn │   │ LiveBorrow│  │ LiveShared  │
              └────┬───┘   └─────┬─────┘  └─────┬───────┘
                   │             │              │
            move   │             │              │ Inc / Dec
                   ▼             │              ▼
              ┌────────┐         │       (count balanced
              │ Moved  │         │        by refcount_balance
              │ {at}   │         │        + cleanup ; otherwise
              └────┬───┘         │        E0508 at fn exit)
                   │             │
                   │             │ free(b)
                   ▼             ▼
              ┌────────┐    ┌─────────┐
              │Dropped │    │ E0503   │   (free on borrow rejected)
              │ {at}   │    └─────────┘
              └────┬───┘
                   │
                   ▼
              ┌──────────────┐
              │MaybeConsumed │   (branch join reached via meet)
              │ {at}         │
              └──────────────┘
```

`LiveShared` participates in transitions through the `RefcountInc` / `RefcountDec` HIR statements inserted by `transforms::refcount_balance` (inc on alias / arg-pass) and `transforms::cleanup` (dec at scope exit). The walker counts both per-binding and emits E0508 if any binding ends the function with retains ≠ releases.

A binding is **branch-aware** : it can be `Moved` on one path and `Live` on the other. At the join point, the lattice `meet` widens to `MaybeConsumed` (E0505 on any subsequent read) ; `Dropped` always wins over readable variants.

## Codes the walker emits today

| Code | Trigger |
|---|---|
| E0501 | `own<T>` consumed on more than one control-flow path (refines retired E0280 with branch-awareness) |
| E0504 | `own<T>` argument transferred from a binding the caller only borrowed |
| E0505 | Conditional consume — one branch consumed, another reached past it, a later read merges them into `MaybeConsumed` |
| E0506 | Use after free — read through a binding after `free(x)` dropped it |
| E0508 | Refcount imbalance — `__retain(x)` calls outnumber `__release(x)` (or vice versa) on a binding |

**Reserved in the same range, never minted today**: E0502, E0503, E0507. The slots are kept open for lattice expansions gated on the loop-fixpoint refinement. The authoritative source is `axle_sema::error::code::ErrorCode` (mirrored in [`../../errors/catalogue.md`](../../errors/catalogue.md)).

## `defer` semantics

`defer { stmt }` registers a deferred frame on the binding state. The walker does **not** apply the defer body's consume / borrow transitions at the registration point — `defer` runs at scope exit. When the scope pops, the walker drains the deferred frames LIFO and walks each body on the post-scope state. A `defer { consume(x); }` followed by a later `consume(x);` in the same scope therefore lands as a double-consume and surfaces E0502.

## Switch / TryCatch / If branch joins

Each arm walk runs on a clone of the entry state. Locals declared inside a branch are forgotten from the per-arm state before `meet`, so the join state never carries dead-binding entries.

## Why a dedicated walker

The counter-based pre-cursor (`E0280` — own parameter referenced > 1) caught nothing that depended on a path. The fixpoint walker covers :

- Moves hidden behind a diverging `if` / `else` (move on branch A, not on B, then use after merge → E0505 via `MaybeConsumed`).
- Moves through loops (move on iter k, use on iter k+1 → E0501 after fixpoint).
- Partial-move patterns on struct fields.
- Closure-capture moves that conflict with later caller-side reads.

`E0280` is retired ; the code remains as a legacy alias on E0501 so older snapshots resolve.

## Current limits

- **Branch-aware**, not value-aware : conditions are not evaluated symbolically.
- No region inference (Rust-style lifetimes) ; reference lifetimes are not tracked beyond the borrow's owning scope.

## See also

- [`keywords.md`](keywords.md) — `own` / `mut` prefixes and the `Shared<T>` type that trigger these analyses
- [`../../sema/checks/ownership.md`](../../sema/checks/ownership.md) — the walker's place in the sema pipeline
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0501-E0508 detail
