# Flow lattice — E0501 to E0508

Dataflow analysis catching use-after-move, double-move, refcount imbalance, and ownership-flow patterns. Branch-aware fixpoint walker over a typed binding lattice.

## Where it lives

`crates/2-sema/axle_sema/src/hir_checks/ownership/flow/` — fixpoint walker over `BindingKey` states. The lattice, the structural walk, and the branch `meet` are the analysis's policy and stay here; the bounded loop-body convergence (`walk_loop_body_fixpoint`, cap 8) rides the shared L0 engine `axle_sema_kernel::dataflow::iterate_to_fixpoint`, alongside `may_throw` (`propagate`) and `returns_owned_string` (`grow_fixpoint`).

## The lattice

Each binding holds one of these `BindingState` values (`flow/state.rs`) at every program point :

```
              ┌─────────┐   ┌───────────┐
              │LiveOwned│   │ LiveBorrow│   entry state, from the param's
              └────┬────┘   └─────┬─────┘   OwnershipKind (Owned → LiveOwned,
                   │              │         Mutable / Borrowed → LiveBorrow)
          consume  │              │  free(b)
                   ▼              ▼
              ┌─────────┐   ┌──────────┐
              │Consumed │   │ Dropped  │    a read past either surfaces
              │ {at}    │   │ {at}     │    E0501 (re-consume) / E0506 (use
              └─────────┘   └──────────┘    after free)

   at a branch join the lattice `meet` widens "consumed on one path,
   readable on the other" to:
              ┌──────────────┐
              │MaybeConsumed │   E0505 on any subsequent read
              │ {at}         │
              └──────────────┘
```

There is no separate `LiveShared` lattice state. Refcount balance is tracked **outside** the state lattice, by two per-binding counters (`retain_counts` / `release_counts` in `flow/tracker.rs`) fed by the `RefcountInc` statements `hir_passes::refcount_balance` inserts at alias and co-ownership store sites and the `RefcountDec` statements `hir_passes::drop_insertion` inserts at scope exit. At function exit the walker emits **E0508** for any binding whose retains ≠ releases.

A binding is **branch-aware** : it can be `Consumed` on one path and readable on the other. At the join point, the lattice `meet` (`flow/state.rs`) resolves each key by these rules :

- `Consumed` on one side + readable on the other → `MaybeConsumed` (E0505 on any subsequent read).
- `Dropped` on either side → `Dropped` (use-after-free already a known error, so it wins).
- `MaybeConsumed` on either side sticks.
- `Consumed` on **both** sides (`if c { take(own w) } else { take(own w) }`) → `Consumed`, keeping the **earliest** span so the double-move diagnostic points at the first move.
- One side missing → take the other.

The catch-all is a `debug_assert`-guarded `LiveBorrow` : the only construction-reachable readable-but-distinct pair is `(LiveOwned, LiveBorrow)`, so in release a stray corruption surfaces as E0504 on the next consume rather than an internal panic.

## Codes the walker emits

| Code | Trigger |
|---|---|
| E0501 | `own<T>` consumed on more than one control-flow path (refines retired E0280 with branch-awareness). A call argument bound to a parameter stamped `ContainerMove::Consumes` — every element a collection mutator (`HashMap.put` / `HashSet.add` / `ArrayList.add`) **takes**, which is a `string`, an owned class or a `Weak<U>` — consumes exactly like an `own` param, so a use after the move-into-collection reports here too. A `string` argument whose source survives the call is not the binding: `hir_passes::container_acquire` wraps it in a `__string_clone` first, so `m.put(s, v); s.length` consumes nothing |
| E0504 | `own<T>` argument transferred from a binding the caller only borrowed (the same guard fires for a `Consumes`-stamped container parameter) |
| E0505 | Conditional consume — one branch consumed, another reached past it, a later read merges them into `MaybeConsumed` |
| E0506 | Use after free — read through a binding after `free(x)` dropped it |
| E0508 | Refcount imbalance — `__retain(x)` calls outnumber `__release(x)` (or vice versa) on a binding |

**Reserved in the same range, never minted**: E0502, E0503, E0507. The slots are kept open for lattice expansions gated on the loop-fixpoint refinement. The authoritative source is `axle_sema::error::code::ErrorCode` (mirrored in [`../../errors/catalogue.md`](../../errors/catalogue.md)).

## `defer` semantics

`defer { stmt }` pushes a clone of the deferred statement onto the top frame of the tracker's `deferred_frames` stack (`flow/tracker.rs`). The walker does **not** apply the defer body's consume / borrow transitions at the registration point — `defer` runs at scope exit. When the scope pops, the walker drains the frame LIFO and walks each body on the post-scope state. A `defer { consume(x); }` after a path that already consumed `x` therefore lands as a double-consume and surfaces **E0501** (E0502 is reserved, never minted).

## TryCatch / If branch joins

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
- No region inference (Rust-style lifetimes) ; reference lifetimes are not tracked beyond the borrow's owning scope. The *direct* escape positions are nonetheless closed structurally — a `borrowed`/`mut` reference returned or stored into a field is rejected (**E0513**, [`../../sema/checks/borrow-escape.md`](../../sema/checks/borrow-escape.md)) — so a borrow cannot trivially outlive its owner even without a region analysis.

## See also

- [`keywords.md`](keywords.md) — `own` / `mut` prefixes and the `Shared<T>` type that trigger these analyses
- [`../../sema/checks/ownership.md`](../../sema/checks/ownership.md) — the walker's place in the sema pipeline
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0501-E0508 detail
