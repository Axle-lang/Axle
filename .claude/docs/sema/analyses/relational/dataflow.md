# The CFG and forward must-dataflow

Two halves: how a structured body becomes a block-granularity `CfgGraph`
(`cfg.rs`), and how the difference-bound state is propagated over it to a
fixpoint (`flow.rs`).

## What the CFG models

`cfg.rs` walks the structured HIR into a block-granularity `CfgGraph`.

**Modelled** — `if`, `while`, `for`, `for-of`, `do-while`, plus `break` and
`continue`.

**Bails the whole function** — `try`, `synchronized`, `defer`, a super-call, a
nested item, and any shape the kernel builder refuses to wire. The bail is total
rather than approximate, and the reason is the asymmetry of the merge:

> a dropped edge removes a merge, and for this must-analysis a missing merge is a
> *more precise* state — i.e. a false fact.

**Assume-nodes.** Each `if` / loop guard becomes a synthetic **assume-node**
carrying its polarised edges.

**The `for` update** runs on **every** path that completes an iteration — the
fall-through and each `continue` alike, as codegen branches a `for`'s `continue`
at its update block. A dropped update would let a continued iteration re-test the
guard at a value the update never produced.

An index access **inside** the update is elidable like any other, but its one
source node is reached by all of those visits: its guard is stamped `Elided` only
when **every** visit proved it in-bounds — a single proof is not a proof of the
paths that did not.

**A `for-of` over a range** (`0..n`) seeds the induction variable's bounds onto
its guard-true (`lo <= v < hi`, or `<= hi` inclusive), unless:

- the body rebinds `v`; or
- a bound is a field / length rather than a bare `Local` / `Param` untouched in
  the body.

Both refusals come from one fact: the range evaluates its bounds once, so a term
a call can move between iterations would turn `v < hi_at_entry` into
`v < hi_now` — a bound the loop never held.

**Everything else** — a `for-of` over anything but a range, and `do-while` —
models only the loop shape. A `do-while` header is a *post*-test: the body is
entered from a `pre` node on the first iteration, and only re-entered through the
header on the latch.

## What invalidates a relation

| Trigger | What it drops |
|---|---|
| A write to the binding | `node_kills` — every relation naming that binding |
| A **field barrier** | the relations the barrier could rebind |

A **field barrier** is a call / closure / task launch or suspension / `&x` that
could mutate `self` (`graph::field_barrier::contains_field_barrier`). Two
refinements narrow it:

- a call is a barrier only when it receives `self` *itself*, or a reference-typed
  bare binding — never a field value like `self.meta`;
- a call to a callee the **purity** summary proves writes nothing and frees none
  is not a barrier at all, whatever it was handed.

The launch and suspension kinds — `Spawn`, `AsyncBlock`, `JoinCreate`, `Await`,
`AwaitTimeout`, `CoroCreate` — are barriers alike: handing control to another
task that can rebind a field the guard still names invalidates the relation just
as a `self`-receiving call does.

## The transfer

`run_dataflow` (`flow.rs`) iterates to a fixpoint. `mod.rs` holds only `run` /
`solve` and the ordering policy.

Merge is **intersection** (`meet_states`, `Dbc::join`): a fact survives only when
proven on every path. The result is therefore trusted **only on convergence** — a
non-converged solve elides nothing.

The per-node transfer, in order:

1. kills
2. barrier reinjection
3. assume edges
4. **`close_fields`**
5. nonneg injection
6. **`close_masks`**

Two of these are load-bearing.

## The closure steps

Four recognisers turn a value-producing shape into an edge. The premises are not
optional — each one is what keeps the edge from being a claim about a value the
seam may not hold.

| Step | Recognised shape | Edge it proves | Premise |
|---|---|---|---|
| `close_masks` | `slot = X & self.mask` | `0 <= slot <= mask` | `mask >= 0` |
| `close_selections` | `target = a < b ? a : b` | `target >= 0` | **both** operands non-negative |
| `close_quotients` | `(base + off) / k`, `(base + off) >> s` | the halving shape | a non-negative dividend |
| `close_products` | `target = base * k + c`, `k >= 1`, `c >= 0` | `target >= base + c >= 0` | `base >= 0`, **and** a constant ceiling on `base` |

The first two live in `consume.rs`; `close_quotients` and `close_products` are
detailed below, and `close_selections`' upper half comes from elsewhere.

### `close_fields`

The sparse merge is *syntactic*: a field↔field relation held directly on one path
and only transitively (through a constructor argument) on another has two
different `DiffKey` spellings, and the intersection drops both. Closing the field
subgraph (+ κ0) to direct edges after each transfer makes the merge *semantic*
for fields.

> The closure is the kernel primitive `close_over = tighten_into ∘ summarize`;
> the kills, the `x := x + c` shift, and the seed/assume tightening are the kernel
> `forget_keys` / `shifted_edges` / `tighten` — `mod.rs` holds only the ordering
> policy.

### `close_masks`

(`consume.rs`) — a masked index `slot = X & self.mask` becomes `0 <= slot <= mask`
**only when the current state proves `mask >= 0`** (`query_diff(0, mask) <= 0`).
It is the difference-domain analogue of the range pass's constant-mask `m >= 0`
guard.

Nonneg locals are injected as κ0 edges at *every* node — a whole-function property,
robust to a counter's own increment kill — so a capacity guard `probed < cap`
composes with `probed >= 0` to prove `cap >= 1`.

### `close_selections`

(`consume.rs`) — a minimum `target = a < b ? a : b` becomes `target >= 0` **only
when the current state proves both operands non-negative**. One is not enough: the
minimum is the *other* one whenever that one is smaller, so a single floor would be
a claim about a value the selection may never take.

Its matching *upper* edges (`target <= a` and `target <= b`, both true at once) are
unconditional, and come from the CFG builder's own recognition instead
(`decompose::selection_operands`, beside the mask / quotient / product
recognisers) — which is the whole point of the rule, since the ordinary join of the
two arms can only say `target <= max(a, b)`, a bound no difference edge names.

What makes it a minimum rather than an arbitrary selection is that the comparison
and the arms close on the same pair in the operator's orientation. Swap the arms
and it is a maximum, which needs no conditional step: `target >= a` is already one
of its own edges.

### `close_products`

(`consume.rs`) — a *scaled* index `target = base * k + c` (`k >= 1`, `c >= 0`,
either the `*` or the `<<` spelling) becomes `target >= base + c >= 0`. It is the
upward mirror of `close_quotients`, which accepts both spellings of a halving in
the same way — `(base + off) / k` and `(base + off) >> s` are the same value for a
non-negative dividend, which is the premise it already gates on. The graph algebra
is the kernel's `scale_bound`; `consume.rs` only says which assignments were
recognised.

Both premises are discharged against the state, and **neither is optional**:

- `base >= 0` — a negative base reverses the scaling;
- a **constant** ceiling on `base` low enough that `base * k + c` cannot wrap.

Multiplication wraps to a *negative*, the opposite of what the transfer asserts,
and nothing downstream catches it — a wrapped index satisfies any `idx < len` it is
later paired with, precisely because it is hugely negative. The ceiling premise is
therefore a **soundness** gate, not a precision one, and it needs its own deeper
query budget (`REL_PRODUCT_CEILING_HOPS`) because that chain runs all the way out
to κ0 rather than stopping at a length term.

The constant it reaches for is the **container-size ceiling**: a class whose
recognised `.size()` accessor returns `i32` cannot report a size above `i32::MAX`,
so an index proven `< recv.size()` is thereby `< 2^31`, and a `2*i+1` on it
demonstrably fits. That ceiling is injected per node beside the `cs_floor`
(`flow.rs`), being the same kind of type-level fact.

The motivating shape is the sift-**child** `l = 2 * i + 1`, whose premise `i >= 0`
comes back round the loop *from the child itself*. The transfer alone settles
nothing; the cycle is closed by proposing `κ0 − i <= 0` as a loop invariant
(`whole_program::propose`, restricted to the bases of a scaling or quotient —
everywhere else the lower bound already has two sources, and a candidate that
re-proves a known fact still costs a full fixpoint round).

## Merge strategies: `meet_states_closing`

A loop that maintains `idx < len` (or `size <= recv.size()`) only *transitively* —
the bound routes through κ0, a counter chain, or the `ContainerSize` bridge rather
than a stored `idx − len` edge — loses it at the sparse per-edge join. Two
mechanisms pin it:

- a universal **container-size floor** `κ0 − ContainerSize <= 0`, injected per node
  (`flow.rs::cs_floor`, sound because a size is never negative);
- a **targeted pre-meet materialisation** (`meet_states_closing`) that, at every
  real merge, queries each `idx − bound` pair and `tighten`s only the proven
  (`q <= 0`) edges into each incoming state *before* `Dbc::join`.

The `bound` ranges over every length flavour (`KeyMap::bound_keys`: `Len` /
`FieldLen` / `ContainerSize` …), not just container sizes. The `idx` side
(`Cfg::index_keys`) is the set of counter-carried bindings — those guarded against
a bound, plus every quotient / product / shift / rebind target that feeds one — so
a plain-array counter recovers exactly as a container size does.

The **lower** half `κ0 − idx` is pinned by the same mechanism and for the same
reason: on the path where `smallest = l` the fact is stored against `l` and
reachable only through the equality, while on the path where `smallest = r` it is
stored directly — two spellings, no common key, dropped.

Cost is `O((idx+bound)·hops)` confined to merge nodes — not the transfer-every-node
close-over that regressed compile time.

### The per-statement CFG-granularity wall

This closes that wall on the dijkstra sift loop. The counter advances by a *rebind*
`i = parent` (`parent = (i - 1) / 2`), not a linear `i = i - 1` (which the `shifts`
transfer already carries). Each statement is its own CFG node, so the rebind's
`forget(i)` severs the transitive `parent → i → len` chain the sparse merge cannot
then recover.

The kernel `eliminate_key` projection — marked per rebind in `cfg.rs::seed`
(`Payload::projects`) and applied in the transfer before the kill — composes
`parent ≤ len` as a *direct* edge first; the generalised merge closure then keeps
`i − len` across the loop header. Both halves are necessary; either alone leaves
the access checked (locked by `relational_sift_rebind_{covered,uncovered}` plus the
IR guard).

## Fault-elision bridge

The recovered proof is consumed by the conditional-fault elision
([conditional-fault-elision.md](../conditional-fault-elision.md)), whose syntactic
guard-walk cannot see a bound established only in the dataflow.

Per `recv.get(i)` / `recv.set(i, v)` call node, `relational::run` harvests the
nodes where the converged state proves `0 <= i < ContainerSize(recv)` into
`HirProgram::discharged_faults` — a side-table mirroring `nonneg_values`: written
here, read by `fault_lower`, rebuilt each compile, not serialised. The field is
named for the general mechanism, not for container accessors: any callee that
faults only under a relational guard qualifies.

`guard::discharged` treats a node in the set as a complete upper+lower proof and
retargets the call to the raw access. Sema stamps the fact, the consumer reads it
(CONV-001), never re-deriving the dataflow.

## Width stamping

`size_ctx::call_record` admits an index actual `X as TP` only after gating
`TP >= the receiver's size width`, and the solve above then proves
`0 <= X < ContainerSize(recv)`. Composed with `size_ceiling` — the accessor's
declared return width, so `ContainerSize(recv) <= 2^(w-1) - 1` — those give
`0 <= X <= 2^(TP-1) - 1`: the truncation `X as TP` keeps its operand's value.

`relational::dataflow::width_stamp` stamps that on the cast — the
`HirCastExpr::narrowing_fit` witness, set to `SignedValue` — and codegen emits
`trunc nsw`, which
lets LLVM fold the `sext (trunc x)` round trip a narrow API forces on its callers.
Measured at `-O0`, with the stamp against without it: `dijkstra_heap` carries `nsw`
on 11 of 14 truncations against 4; `graph_bfs_hashset` 10 of 10 against 9.

The premise is **not** "a length fits in `i32`" — `ArrayList.len` is declared
`i64`. It is that `size_ctx` equates `recv.size()` with the term
`ContainerSize(recv)`, an equation every `Elided` this engine has ever stamped
already rests on. If it fails, the program is already performing an unguarded
out-of-bounds access, and the marginal harm of the `nsw` is turning a wrong value
into poison in a program that is already writing out of bounds.

### Why the witness carries its provenance

`Stamped<NarrowingFit>` exists because two passes write the field from premises
that cannot see each other:

- `range` proves a *value* premise and rewrites its verdict every round, negative
  answers included;
- a *width* premise holds for values the interval domain routes to ⊤ because they
  came out of memory.

`range::carry::narrowing_fit` therefore rebuilds only its own verdict. What that
exclusion protects is visible in `strmap_intensive`, whose unstamped truncations
are SipHash digests cut down on purpose: a rise there would be a miscompile, not a
win — which is why a truncation outside the index slot of a discharged
bounded-accessor call is never in the set.

## See also

- [domain.md](domain.md) — the difference-bound kernel
- [invariants.md](invariants.md) — the class-invariant tier
- [interprocedural.md](interprocedural.md) — whole-program fixpoint
- [../relational.md](../relational.md) — routing index
