# `drop_insertion`: reclaim of superseded values

Part of [`drop_insertion`](../drop-insertion.md). This page answers one question: when a
store overwrites an owned value, which pass releases the value it displaces, and
when it leaves that value to leak. Three places hold a store: an owned **field**
(here), an owned **local** (here), and a **string accumulator** (here). An element
of an owned array has its own page, [`elements.md`](elements.md).

## Field reclaim

A store into a field ends one generation of the place and begins the next.
`fields::field_store` decides the generation it ends, on the function's one ledger, in
this order:

1. A local that still reads the old value (`let old = self.buf`) is offered the
   release. It is owed at that local's own block.
2. Otherwise, when `field_plan` proves the field single-owner, the old value is
   released right before the store. The release uses the destructor's own
   `FreeArray`, `DropObject` or `FreeString` shape (`synth_dtor::field_cleanup`).
3. Otherwise the old value is left alone, and the ledger holds the `Decline` that
   says why.

The decline reasons are `Decline` in `fields/field_store.rs`:

| `Decline` | Why the old value is left alone |
|---|---|
| `NotEligible` | whole-program eligibility refused the field: aliased out somewhere, a store that does not move a unique owner in, a base or derived view, or a refcounted slot |
| `ImpureReceiver` | re-reading the receiver is not free of effect, so the release cannot address the object without evaluating it twice |
| `ValueReadsField` | the stored value reads the field, and the release runs first; refused rather than reordered |
| `FirstStore` | nothing is displaced: the slot holds what `zero_init` left |
| `NotStraightLine` | a constructor store inside a branch or nested block, where whether an earlier store ran is not known |
| `NotSelfReceiver` | a constructor store whose receiver is not `self` |

`field_plan`'s eligibility is whole-program, and it is solved before any body is
rewritten. A field qualifies when it is a single-owner owned slot of a standalone
class, when no value is ever aliased out of it, and when every store moves a unique
owner in. Any doubt leaks, and nothing is double-freed.

A displaced **array** is the one value whose elements the proof does not carry. It
says the *buffer* is single-owner, not the slots: a slot read can move an element
into another owned buffer (the grow idiom `bigger[i] = old[i]`, where the old
buffer is then overwritten), and no pass tracks a move at element granularity.

- When the field's element cleanup would release a slot the move already handed on
  (`ArrayElementCleanup::releases_a_moved_element`: `FreeString`, `DtorThenFree`,
  `TraitObject`, and `WeakDec`, whose move has no matching increment), the reclaim
  asks `elements::element_reclaim::FieldElementOwners::never_read` — the same
  written-never-read scan `element_reclaim` uses.
- A field whose slots nothing reads anywhere in the program keeps the walk.
- Every other field is freed **bare**: the buffer goes, its elements are
  abandoned. That is a leak, and it is the direction to be wrong in.

Inside a **constructor**, a field's first store displaces nothing, because the slot
holds what `zero_init` left. A store releases only when an earlier store to the same
field sits in the body's own statement list. That covers a field initialiser that
the constructor assigns over. The "same field" is a place, so it carries the
receiver: only a store through `self` is about this object's `zero_init` value. A
store through another object's receiver (`parent.next = …`) neither displaces a
value this constructor placed nor marks the pair as stored, so the first `self`
store of that field is still its initialisation.

## Local reclaim

At an eligible `s = V` reassignment of an owned single-owner local, the pass
prepends `mk_dec_stmt(s)`. This is the same origin-aware cleanup that the local gets
at scope exit, so the statement frees the superseded buffer with the right shape.
A `DropArray`, for example, reads the header and the tier and does not use a bare
`free`.

### The floor

`reclaim::local_reclaim::eligible_reassigned_locals` is flow-insensitive. A local qualifies
when all of these hold:

- it has a reclaimable owned type;
- its initialiser is a fresh allocation;
- it is reassigned at least once;
- no move or alias takes its value out — a store, a moved argument, an aggregate
  operand (struct, array, tuple, enum payload, concat slot) or a retaining
  constructor argument, stated once in `reclaim/aliasing.rs` and read by both
  stages — and no reassignment reads the local itself;
- every assigned value is a direct fresh allocation of a tier the free matches.

The move predicates are shared with `field_plan` through
`axle_hir_facts::ownership::reclaim`.

### The flow-sensitive refinement

`local_flow`, with the `local_cfg` HIR-to-CFG bridge, adds sites that the floor
misses. The floor's "never aliased anywhere" gate rejects a local that is aliased
early and then freshly reassigned. Such a local uniquely owns its later values, so
the flow pass can reclaim at those later stores. The refinement only adds sites. It
never removes one that the floor found.

- **Lattice:** per slot, `Unique ⊑ Bottom ⊑ Aliased`. The solve is the kernel's
  worklist engine, `axle_sema_kernel::dataflow::solve_forward`, over the body's CFG.
- **Order:** states are ordered by how much each one forbids. `Unique` is the lattice
  bottom, so climbing the lattice means losing the right to reclaim.
- **Shapes covered:** linear code, `if`, `while` and nested blocks. Any other
  control flow, or a candidate inside intra-expression control flow, makes the pass
  fall back to the floor.
- **Reclaim point:** each store where the slot is `Unique` on entry. Sites are keyed
  by the assignment's node id (`flow_extra_sites`). The in-state is read back through
  `dataflow::arriving_at`.
- **Non-convergence:** a solve that does not converge yields no site at all.
  `Solved::trusted` returns a fixpoint and nothing else.
- **Positions:** a statement-position store (`s = V;`) and a tail-position store
  (`if { s = V }`) are both reclaimed.

## String accumulators

A `string` is off the reclaim path above, because its superseded value may be read by
the store itself (`s = s + s`). It has its own reclaim, in `reclaim/string_reclaim.rs`.

- **Qualifies:** a **string accumulator**. The predicate
  `hir_analyses::memory::string_accumulator` states the rule once
  (`Usage::is_accumulator`): exactly one declaration, declared from an owning
  initialiser, at least one owning store, every write an owning store, every read
  either a copy or the whole returned value, and no closure capture. The body must
  also not be async, carried, or one that launches a task, builds a lambda or an
  async block.
- **Rewrite:** at each store, `let old = s; s = V; StringFree(old)`, which is what
  `release_superseded` emits. The old value is registered for a scope-exit
  `StringFree` as well. The new value is computed first, so `s = s + s` reads the
  old buffer before it is freed.
- **Otherwise:** any other read, write, capture, launch or async body leaves the
  local alone.

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| A field store that `field_plan` declines (an aliased field, a subclass origin, a non-unique store) | Designed to leak. The old value is not released. | `field_plan` eligibility, once the aliasing fact is provable |
| A reassignment whose value is not a direct fresh allocation, or whose function has unmodelled control flow or a non-convergent solve | The superseded value leaks. The floor and the flow pass both decline. | `local_flow`'s shape coverage and the `local_cfg` bridge |
| A string accumulator that is captured, launched, read in another shape, or sits in an async body | Left alone, so each superseded string leaks | the `string_accumulator` predicate, and a per-store release that covers those reads |

## See also

- [`ledger.md`](ledger.md): the filing door, `BeforeFieldStore` and the reassignment rules these releases use.
- [`elements.md`](elements.md): the element store, the other place a store reclaims.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
