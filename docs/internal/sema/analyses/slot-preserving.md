# `slot_preserving` — what may run while a container slot is live

**What.** One question asked of a function body: can running it change **which
storage an index taken earlier designates**?
(`hir_passes/idioms/upsert_idiom/slot_preserving.rs`)

**Why.** `upsert_idiom` carries a container slot index across calls; a rehash
under it makes the write go through a stale index.

**How to read it.** The window, what the roles claim, the classification, then the
limits and guards.

A **slot** here is the index a hash container hands back for a key: an integer
that names the entry's storage until the next structural change. Holding that
index across further calls is only safe while nothing reshapes the container.

The only consumer is
[`hir_passes::upsert_idiom`](../transforms/overview.md), which spends one probe
where the source spends two and carries the index the probe returned across two
further calls:

```text
let __slot = m.<probe>(k);              index taken here
let c      = m.<slot_read>(__slot, d);  ─┐
let __upd  = <the update expression>;    ├─ the window
if (__slot >= 0) {                       │
    m.<slot_write>(__slot, __upd);      ─┘  index used here
} else {
    m.<insert>(k, __upd);                   no index on this arm
}
```

A rehash reallocates the table and re-places every entry, so an index taken
before one addresses a different entry after it — or none. That is not a load of
the wrong value; it is a **write through a stale index into a freed buffer**.

```text
 probe            slot 3 ──► entry (k = a)     index 3 handed out
 window           rehash: table reallocated, entries re-placed
 slot_write(3)    slot 3 ──► freed buffer      the write lands nowhere valid
```

## What the `@upsert` roles do and do not assert

The five roles say *which* method plays each part — never with what signature.
The three the rewrite synthesises calls to are checked for that separately
(`upsert_idiom/shape.rs`): arity, types relative to `lookup`, and which
parameter carries the slot, read off the body rather than assumed. A container
that cannot be called the way the rewrite calls it is refused, which is what
keeps a swapped parameter pair from becoming a wrong answer and a short one from
becoming an LLVM verification failure. The same check refuses a role that
declares an exception in `!`: the emitted call carries an empty effect, so a
class the source never had to handle would become an uncovered throw site after
the fusion. The source keeps its two probes and its own contract.

Only the two inside the window carry a claim about *behaviour* the compiler
checks.

| Role | In the window | Claim | Held by |
|---|---|---|---|
| `probe` | no — it hands the index out | names the slot `lookup` would have read | the author |
| `slot_read` | **yes** | leaves the index addressing what it addressed | **this analysis** |
| `slot_write` | **yes** | same | **this analysis** |
| `insert` | no — runs on the arm with no index | inserts under the key | the author |
| `lookup` | no — replaced by the rewrite | reads without mutating | the author |

A container whose `slot_read` or `slot_write` is not proven is left alone
exactly like one that declared nothing: one probe instead of none, never a bad
write.

## The classification

A function is *slot-preserving* when it stores no whole field, allocates
nothing, frees nothing, and calls nothing that fails the same test.

| Operation | Verdict | Because |
|---|---|---|
| `self.values[i] = v` | preserving | writes an element; the buffer, its length and every other index are untouched |
| `self.len = n` | disturbs | the scalar fields *are* the geometry — a capacity, a mask, a load factor |
| `self.values = …` | disturbs | replaces the buffer the index addresses |
| `*p = …` | disturbs | the target is whatever `p` points at, which may be a field |
| `new C(…)`, `malloc`, a concat | disturbs | allocation can rehash a container reached another way |
| a `free` / teardown statement | disturbs | releases a buffer an index may address |
| `throw`, `try`, `defer` | disturbs | runs teardowns on a path the walk does not follow |
| a call to a readable body | that body's verdict | propagated |
| a native, an import, a trait or an indirect target | disturbs | the body cannot be read, so nothing is proven |
| a builtin or a vector op | preserving | a compiler intrinsic reaches no user field |

Both classifications are exhaustive matches over `HirStmtKind` /
`HirExprKind` (`stmt_is_preserving`, `expr_is_preserving`), so a variant added
later must be classified and the build says so. Everything not named preserving
disturbs.

## Shape

One body walk per function collects the seed predicate and the concrete callee
edges; the taint is propagated up the inverse (caller) call graph by
`axle_sema_kernel::dataflow::propagate`, the same engine
[`nofree`](effects.md) rides. A function the taint never reached is
slot-preserving.

It is **computed by its consumer at the moment of use**, not stamped on the
program. The pass that asks runs the analysis and reads the answer itself, so
the answer cannot go stale between a stamp and its read.

It has no schedule row of its own: `upsert_idiom::run`, a pre-check row, computes
it when it starts.

## Safe direction

Claiming *preserving* for a function that rehashes is memory corruption with no
diagnostic. Claiming *disturbs* for one that does not costs a probe. So every
unknown resolves to "disturbs", and the result is a lower bound on what is safe.

## The second half of the window

The update expression is evaluated between the probe and the write, and it is
not a method of the container — so it is gated separately, by
`upsert_idiom::inert::computes_in_place`: it must contain no call at all. A call
there can reach the probed container through an alias that names neither the
receiver nor the key, which is why "does it mention the map" is not the question
that settles it.

The same expression must not **rebind** the receiver or the key. The fused miss
arm re-reads the key for its insert, after the update value ran, so
`put(k, k = other)` would insert under the rebound key where the source inserted
under the one the probe saw; rebinding the receiver lands the write on whatever
the name means then. `assigns_local` in
`crates/2-sema/axle_sema_passes/src/hir_passes/idioms/upsert_idiom/recognise.rs` reads
write targets out of the `HirLValue` of an `Assign` / `Compound` / `IncDec`, the
half a `Local`-leaf walk cannot see. Writing any *other* local in the update
value stays admitted.

## What the proof does not cover

- **A false negative costs a fusion, never correctness.** A `slot_write` that
  writes an unrelated scalar field — a counter, a dirty flag — is refused even
  though it moves no geometry. The analysis distinguishes element writes from
  field writes, not geometry fields from bookkeeping ones.
- **A delegating body is only as provable as what it calls.** A `slot_write`
  that reaches a native shim is refused, because the shim's body is not readable.
- **It proves slot validity, not semantics.** That `slot_write` targets an
  *occupied* slot, and that `probe` names the slot `lookup` would have read, stay
  the author's claims. Their failure is a wrong number, not a bad write.
- **Element writes into control metadata are admitted.** Writing `self.meta[i]`
  changes what a *future* probe finds; it does not move the storage an index
  already taken addresses, which is the only property claimed here.

## Guards

| Guard | Holds |
|---|---|
| `slot_preserving.rs` unit tests | the classification: element vs field store, transitivity, cycles, a native callee, allocation |
| `upsert_idiom/tests.rs` update-value write targets | an update that rebinds the key or the receiver is refused (`test_upsert_update_rebinding_the_key_is_refused`, `test_upsert_update_rebinding_the_map_is_refused`); one that writes an unrelated local still fuses |
| `tests/samples/compile_pass/collections/upsert_fusion_answers_the_same.axle` | end to end — `Audited` declares all five roles and writes a field in its `slot_write`; its `writeCount()` must be zero, which it is only if the fusion declined |
| `axle_cli` `upsert_idiom_ir::test_upsert_refuses_a_container_whose_slot_write_is_unproven` | the refusal by name, with a non-vacuity assertion that the container is still driven |
| `axle_cli` `upsert_idiom_ir::test_upsert_fuses_exactly_the_eligible_pairs` | the other direction — the stdlib `HashMap` and the proven user container still fuse, and the set of fused pairs is exactly the eligible one |
| `tests/samples/compile_pass/collections/upsert_shape_refusals.axle` | `Swapped` takes its slot second and `Narrow` takes one argument fewer; without the shape check the first answers 1 and the second fails LLVM verification |
| `axle_cli` `upsert_idiom_ir::test_upsert_refuses_a_container_it_cannot_call` | both refusals by name, each with its non-vacuity assertion |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Declared `slot_read` / `slot_write` that is not proven | fusion refused, one probe instead of none | `upsert_idiom/slot_preserving.rs` classification |
| Scalar bookkeeping field write in `slot_write` | refused: no geometry/bookkeeping split | `stmt_is_preserving` / `expr_is_preserving` field-store arm |

## See also

- [`../transforms/overview.md`](../transforms/overview.md) — where `upsert_idiom` sits and why
- [`effects.md`](effects.md) — `nofree`, the analysis this one mirrors
- [`../../stdlib/collections.md`](../../stdlib/collections.md) — the `HashMap` roles
- [`../../language/resources-and-annotations.md`](../../language/resources-and-annotations.md) — `@upsert` as a language surface
