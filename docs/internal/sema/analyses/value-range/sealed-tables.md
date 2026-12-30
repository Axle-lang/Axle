# Element intervals of sealed tables

**What.** The element interval of a local array table that nothing but its own name can reach.

**Why.** `count[table[i]]` is in bounds when every cell of `table` is below `count.length`, and that holds whichever loop reads the table.

**How.** `sealed_tables::element_ranges` joins the initializer and every store once per function, before the interpretation starts, and the interpreter's `Index` read returns the join.

**How to read it.** Which table qualifies, how its interval is joined, then the recurrence case.

```text
 function body
   │
   ├─▶ declared.rs   which locals are tables, what the initializer wrote
   ├─▶ uses.rs       which are sealed, what their stores hold
   ├─▶ ranges.rs     initializer ∪ stores, evaluated through unbound.rs
   └─▶ inductive.rs  a proposed interval for a table that reads itself
          │
          ▼
   RangeCtx::element_ranges ──▶ eval of t[i] ──▶ Elided, nonneg claims
```

| In the code (`bounds/range/sealed_tables/`) | Entry point |
|---|---|
| `mod.rs` | `element_ranges` (re-export of `ranges.rs`) |
| `ctx.rs` (in `bounds/range/`) | `RangeCtx::cell_read` |

| Fact | Writer | Proves | Reader | If the proof fails |
|---|---|---|---|---|
| `RangeCtx::element_ranges` entry (not on the HIR) | `sealed_tables::element_ranges` | every cell of the table is within the interval | the `Index` read of `eval` | the read is ⊤, so the dependent check stays |

**`count[table[i]]` is in bounds when every cell of `table` is below `count.length`.** For a
local `table` whose only writer is `table[i] = (x >> 30) & 3`, that is a fact about the
**program**, not about any loop: each cell holds what the initializer put there or one of the
stored values, so their join bounds any read of any cell, whatever order the stores run in.
`sealed_tables` computes that join once per function, before the interpretation starts, and the
`Index` read transfer returns it.

## Sealed

**A table qualifies when it is declared once, with known cells, and every occurrence is
sanctioned.** Declared exactly once, in this function, over an integer element type, by an
initializer of one of three forms:

| Initializer | What the cells hold before the first store |
|---|---|
| `T[n](v)` | `v` in every cell |
| a literal naming every cell | the literal's elements |
| `T[n](v)` with `fill_elision` | nothing: either `unzeroed_alloc` proved a later loop writes every cell before any read, or `array_idioms::calloc_elision` found an exhaustive non-zero `ArrayFill` right after the allocation, so a cell only ever holds a stored value |

Every occurrence of the local anywhere in the body is one of four positions:

| Position | Why it is harmless |
|---|---|
| `t[i]` read | reads a cell |
| `t.length` | reads the count |
| `t[i] = v` | the one write whose value is known — joined into the table |
| the compiler's release (`Free`, `FreeArray`, `DropArray`, `DropOwnedObject`) | ends the life, reads no cell |

**The check is a count, not a catalogue of bad uses.** All occurrences of the local are tallied,
the occurrences in those four positions are tallied again, and the table is sealed when the two
agree. A use nobody listed is an occurrence nobody sanctioned, and unseals by construction:

- a call argument, a `return`, a cast to a raw pointer, a spread, a `for-of` source;
- a whole-table assignment;
- the destination or source of an `ArrayFill` / `ArrayCopy` / `ArrayMove` idiom;
- a vector builtin's buffer, a `NewArray` `supersedes` source.

Three uses are not occurrences of the local and are named:

| Use | Why it unseals |
|---|---|
| a closure capture | the closure is a second writer |
| `&t[i]` | the local sits in a sanctioned position, but the address opens a write channel |
| a compound / `++` update of a cell | its result depends on the old cell, so it cannot be joined |

A lambda that was never hoisted is code this pass cannot read, and unseals every table of its
function. A `new T[n]` is a table when it starts from known contents: a zeroed one joins the
constant `0` with its stores, an unzeroed one is the join of its stores alone (an elided-fill
table), and one that supersedes a buffer is not a table, since its cells hold the replaced
buffer's contents.

## The element interval

**It is the kernel's join with the width discipline, over the initializer and every store**
([domains](../../../overview/kernels/domains.md#storage-cells)). An elided-fill table has no
initializer contribution: its interval is the join of its stores alone
(`Interval::stored_contents`), and a table nothing writes has no entry. An entry equal to the
element type's window says nothing and is not kept.

Each store value, and the initializer, is evaluated by the ordinary evaluator
(`sealed_tables/unbound.rs`, one copy per value) under an **environment that holds only the loop
counters the store sits inside**: a `for x of lo..hi` counter the body does not write keeps its
induction interval, so `t[i] = i` stores `[lo, hi)`. Any other local contributes the whole
window: wider than any flow-sensitive answer, and therefore sound wherever the store runs. A
counter read outside its loop, or written in its body, is unbounded.

A store that reads a table (`t[i] = t[j] + 1`) reads it as ⊤ for the same reason, which widens
that table to its window. One pass is enough, because no table's interval feeds another's.

## A table that reads itself

**A recurrence's interval is checked, not derived.** `ways[a] = (ways[a] + ways[a - c]) % M` —
the dynamic-programming recurrence — stores a value computed from the table's own cells, which
the rule above reads as ⊤. `sealed_tables/inductive.rs` proposes an interval `C` and keeps it
when:

1. the cells start inside `C`;
2. every store, evaluated with each cell read as `C` and confined to the cell width, lands
   inside `C` again.

Each cell holds the initial contents or a stored value, and a stored value is computed from cells
already in `C`. So `C` holds at every moment, whatever the order, count or reachability of the
stores.

The proposals are the magnitudes the body pins values to — the widening ladder's `% C` and
`& mask` rungs (`RangeCtx::widen_thresholds`) — as `[0, m]` then `[-m, m]`, smallest first, at
most `PROPOSAL_LIMIT` magnitudes. Only a sealed table whose first-pass join said nothing and
whose stores read one of its cells is tried.

Checking rather than trusting has two consequences:

- the non-negative form is refused when a cell can start negative, or when the sum of two cells
  can wrap the cell type (the wrapped sum is negative; a signed remainder is below the modulus in
  magnitude whatever it divides, so only the symmetric form survives);
- a body with no modulus proposes nothing, and a store that climbs (`t[i] = t[j] + 1`) is
  inductive at no proposal.

What it buys is the unsigned remainder. With the cells in `[0, M - 1]` the dividend
`ways[a] + ways[a - c]` is non-negative, both operands of the `%` are recorded, and codegen emits
`urem` instead of the signed multiply-high sequence — a 128-bit product a `<2 x i64>` vector has
no instruction for.

Guard: `optimize/modular_table_recurrence_proven.axle` and its control
`optimize/modular_table_recurrence_negative_keeps_signed_rem.axle`, through
`crates/6-tools/axle_cli/tests/integration/modular_table_rem_ir.rs`.

Guard: the recurrence tests in
`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/range/sealed_tables/tests.rs`.

## Window and direction

**One writer, read-only after.** `sealed_tables::element_ranges` is called from the one place a
`RangeCtx` is built (`interpret_function`), so the interprocedural re-run recomputes it under its
own parameter seeds. The result is complete before the first expression is evaluated.

It is not a stamp on the HIR, so nothing downstream reads it. The facts it enables reach codegen
as the existing `Elided` policy and the range claims stamped on nodes ([nonneg-values.md](nonneg-values.md)).

**Which way conservative runs.** A table that fails to seal reads ⊤, the pre-existing answer, so
every failure costs an elision and none costs safety.

Guard: the unit tests in
`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/range/sealed_tables/tests.rs`, one per unsealing
use.

Guard: `optimize/array_element_range_covered.axle` with its two controls
`array_element_range_uncovered_escapes.axle` and `array_element_range_uncovered_wide_store.axle`,
whose runtime halves exit through the trap a wrong elision would remove
(`array_element_range_ir`).

---

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Table with an unsanctioned use | unsealed, so every read is ⊤ | `bounds/range/sealed_tables/mod.rs` sanctioned positions |

## See also

- [`range.md`](range.md) — the interpreter that reads the join at each `Index` site
- [`../../../overview/kernels/domains.md`](../../../overview/kernels/domains.md) — the cell join's width discipline, which the element interval is an instance of
