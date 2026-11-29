# `memory/` — ownership, at the level of collections

> Last review: 2026-11-29

| File | Object | Status |
|---|---|---|
| [`owned-collections.md`](owned-collections.md) | `ArrayList<T>` / `HashMap<K,V>` / `HashSet<T>` soundly hold a `Shared<U>`, never a by-value class element nor a `own U` | **viable** — the `Shared<U>` half is in the tree; the other is not. The by-value class element is refused by `E0604`. Ledger tracking `§81`; overlaps the shared-objects proposal `.claude/roadmap/object-sharing.md` |
| [`ownership-contract.md`](ownership-contract.md) | the target memory contract (ownership, sharing, release, tier) extracted from the November API review | **partly delivered** (`share` / `unshare` / `downgrade` / `upgrade`, `new T[n]`, `drop x;`); remaining: `new stack\|arena\|heap`, `arena { }`, `own x` at the call site (`§484`) |
| [`arena-placement.md`](arena-placement.md) | the arena as soon as it is safe: confined arrays, lent arguments, elements to finalise, owned children of an arena object | **execution plan** — ledger tracking `§668` to `§672` |

The plan fixes the boundary of what the compiler can prove for a collection. It also bounds the resource analysis of [`../resource-audit/`](../resource-audit/README.md): a collection element retained without proof is a **conservative leak**, hence the upper bound of the memory retained by a body that uses it. Extending the proof narrows the range.
