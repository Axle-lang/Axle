# Relational bounds-check elision — `hir_analyses/relational/`

A read-only guard-elision analysis that reasons **between variables**, where
[`value-range`](value-range.md)'s per-value interpreter and the lowering-time
[`bounds`](../typing/bounds-analysis.md) inference reason against **constants**.
It stamps `BoundsCheckPolicy::Elided` on an `arr[i]` whose index a chain of
difference relations proves within `[0, len(arr))`, and codegen reads the field
exactly as for `range` — *sema decides, codegen transcribes* (CONV-001). It only
ever upgrades a still-`Checked` access; an un-run pass leaves every guard intact.

Runs after `range` / `bounds_dom` / `bounds_redundancy` in the schedule (see
[`lowering-stamps.md`](lowering-stamps.md)), so it is the last, most powerful
tier: what the cheaper passes could not fold, it composes.

## What it closes that the others cannot

- **Transitive chains** — an outer guard `if (n <= a.length)` and a loop guard
  `i < n` compose to `i < a.length` on a *runtime-length* `a` (`range` only
  bounds against a compile-time `N`).
- **Merges** — where *both* arms of a branch establish `size < cap` (the
  grow-capacity staircase), `size < cap` survives the merge.
- **Variable AND-masks** — `arr[i & self.mask]` against a runtime buffer, where
  `bounds::infer` handles only a *constant* `a & C`.
- **Container class invariants** — the SwissTable `self.keys[h & self.mask]`,
  which rests on a non-local `mask == cap - 1 ∧ keys.length == cap ∧ cap >= 1`
  spanning the constructor, the grow method, and the accessor.

---

## 1. The kernel difference-bound domain (L0)

`crates/2-sema/axle_sema_kernel/src/relational/mod.rs` — language-agnostic
mechanism (R-09), it never names an Axle type. A relation `hi - lo <= c` is a
weighted edge `lo →(c) hi`, stored as a **sparse** `MapLattice<DiffKey, MaxBound>`
(not a dense DBM):

- `DiffKey { hi: u32, lo: u32 }` — opaque `u32` keys; the kernel ignores their
  meaning.
- `MaxBound(i128): Lattice` — `join` = max (the looser bound survives a merge),
  `POS_INF = i128::MAX` (absent = ⊤), `NEG_INF = i128::MIN` (⊥). Bounded height ⇒
  the fixpoint terminates.
- **κ0** = key `0` = the constant `Zero`: `i >= 0` is `κ0 - i <= 0`, so
  non-negativity rides the same graph.
- `query_diff(dbc, hi, lo, max_hops)` — a hop-capped Bellman–Ford
  (`axle_common::limits::REL_MAX_HOPS`) returning the tightest `hi - lo` bound, or
  `POS_INF` when nothing is proven (conservative). `O(max_hops · E)` over the
  seeded edges only. Each round reads the **previous** round's distances, so the
  answer is exactly the ≤ k-edge bound: relaxing in place would let one round
  cascade an arbitrarily long chain whenever the edge iteration order ran along
  it, making what gets elided depend on the order terms happened to be interned.
- `relax_from(dbc, lo, max_hops)` — the same walk yielding the **whole row** at
  once. Asking for many bounds sharing one subtrahend (a summary, a closure, a
  pre-merge pin) goes through this: one relaxation per *source* rather than one
  per *pair* takes the closure that runs at every CFG node from
  `O(K² · hops · E)` to `O(K · hops · E)`.

The zone transfers the Axle side needs are also kernel primitives (language-
agnostic, each property-tested against a brute-force oracle like `query_diff`):
`tighten` (single-edge meet — keep the smaller bound), `forget_keys` (project
out a reassigned/killed variable — only ever loosens), `eliminate_key` (the
*exact* single-variable projection: compose every `x → key → y` path into a
direct `x → y` edge, then forget `key`, so a bound held only transitively through
a rebound variable survives — the Fourier–Motzkin/zone "project one clock" step,
property-tested to leave every surviving-pair query unchanged), `shifted_edges`
(the `x := x + c` transfer, returned for re-assertion after the kill), and
`close_over` (`= tighten_into ∘ summarize` — materialise every transitive
difference among a key set as a direct edge so a relation survives the sparse
syntactic merge). The
interprocedural trio `summarize` / `rename` / `tighten_into` lives beside them
(`summary.rs`), as do `tighten_all` (a batch narrow — a plain `set` loop lets a
looser edge clobber a tighter one by arrival order), `lower_edges` (the half of a
key's relations that survives an unquantified upward move) and `pin_pairs` (see
§3). `KeyIntern` is the term→key table: sentinel reserved at key 0, a hard cap
refused conservatively, and **deterministic** iteration, so the key space cannot
vary run to run. `axle_sema` holds only the HIR→key *mapping* and *policy*; the
graph algebra is entirely kernel.

Two kernel fixpoint drivers run *downward*, for facts a least fixpoint from
"nothing proven" can never bootstrap because they are mutually inductive with no
base case: `dataflow::gfp` refines a candidate set to its largest
self-consistent subset (used by the class-invariant verify and the positivity
tier), and `dataflow::loop_invariant` applies the same guess-and-verify around a
loop — assume at the header, verify at the back edge. The latter drives the
whole-program tier of §8 (`whole_program.rs`).

Rejected: a dense zone/DBM (`O(V³)` closure + densifying merge = a compile-time
cost the pass cannot pay).

## 2. The Axle→kernel mapping — `terms.rs`, `decompose.rs`

`terms.rs` owns the vocabulary (`Term`, `Place`, `Rel`) and the `KeyMap`
interning table; `decompose.rs` owns the *policy* that reads an HIR condition
into difference constraints. `Term = Zero | Local(u32) | Param(u32) | Len(Place)
| Field(u32) | FieldLen(u32)
| ContainerSize(Place) | PlaceField(Place,u32) | PlaceFieldLen(Place,u32)` maps
an HIR shape onto an opaque key via `KeyMap` (capped at
`axle_common::limits::REL_MAX_KEYS`). `self` is `SelfExpr` **or** `Param(0)`
(`is_self`) — sema lowers a method body's receiver to `Param(0)`. `Field(i)` /
`FieldLen(i)` are **self**-rooted; `PlaceField(place,i)` / `PlaceFieldLen(place,i)`
are their place-rooted generalisation — the same field / buffer-length relation
off *any* bare place, so `arr.count` on a parameter and `v.count` on a
constructed local carry the field terms `self.count` does. This is what lets a
verified class invariant instantiate onto **any** instance (a param at entry, a
local at its `new C()` construction node), not only `self`. `ContainerSize(place)`
is the logical `.size()` (vs the physical `Len`). `decompose` (`decompose.rs`)
turns a comparison (threading `&&` / `||` / `!`) into difference constraints;
`seed_assign` (`seed.rs`) turns `target = rhs` into the equality / modulo-upper /
malloc-length edges it proves.

## 3. The CFG + forward *must* dataflow — `cfg.rs`, `flow.rs`, `mod.rs`

`cfg.rs` walks the structured HIR into a block-granularity `CfgGraph`: each
`if`/`while` guard becomes a synthetic **assume-node** carrying its polarised
edges; a write invalidates every relation naming the binding (`node_kills`); a
call / closure / `&x` that could mutate `self` is a **field barrier**
(`extract::contains_field_barrier` — refined: a call is a barrier only when it
receives `self` *itself*, not a field value like `self.meta`).

`run_dataflow` (`flow.rs`) iterates to a fixpoint (`mod.rs` holds only `run` /
`solve` and the ordering policy). Merge = **intersection** (`meet_states`,
`Dbc::join`) — a fact survives only when proven on every path — so the result is
trusted **only on convergence** (a non-converged solve elides nothing). The
per-node transfer, in order: kills → barrier reinjection → assume edges →
**`close_fields`** → nonneg injection → **`close_masks`**. Two of these are
load-bearing:

- **`close_fields`** — the sparse merge is *syntactic*: a field↔field relation
  held directly on one path and only transitively (through a constructor
  argument) on another has two different `DiffKey` spellings, and the
  intersection drops both. Closing the field subgraph (+ κ0) to direct edges
  after each transfer makes the merge *semantic* for fields. (The closure is the
  kernel primitive `close_over = tighten_into ∘ summarize`; the kills, the
  `x := x + c` shift, and the seed/assume tightening are the kernel `forget_keys`
  / `shifted_edges` / `tighten` — `mod.rs` holds only the ordering policy.)
- **`close_masks`** (`consume.rs`) — a masked index `slot = X & self.mask`
  becomes `0 <= slot <= mask` **only when the current state proves `mask >= 0`**
  (`query_diff(0, mask) <= 0`). The difference-domain analogue of the range
  pass's constant-mask `m >= 0` guard. Nonneg locals are injected as κ0 edges at
  *every* node (a whole-function property, robust to a counter's own increment
  kill) so a capacity guard `probed < cap` composes with `probed >= 0` to prove
  `cap >= 1`.

- **`close_selections`** (`consume.rs`) — a minimum `target = a < b ? a : b`
  becomes `target >= 0` **only when the current state proves both operands
  non-negative**. One is not enough: the minimum is the *other* one whenever
  that one is smaller, so a single floor would be a claim about a value the
  selection may never take. Its matching *upper* edges (`target <= a` and
  `target <= b`, both true at once) are unconditional and come from
  the CFG builder's own recognition instead (`decompose::selection_operands`,
  beside the mask / quotient / product recognisers) — which is the whole point
  of the rule, since the
  ordinary join of the two arms can only say `target <= max(a, b)`, a bound no
  difference edge names. What makes it a minimum rather than an arbitrary
  selection is that the comparison and the arms close on the same pair in the
  operator's orientation; swap the arms and it is a maximum, which needs no
  conditional step (`target >= a` is already one of its own edges).

- **`close_products`** (`consume.rs`) — a *scaled* index `target = base * k + c`
  (`k >= 1`, `c >= 0`, either the `*` or the `<<` spelling) becomes
  `target >= base + c >= 0`, the upward mirror of `close_quotients` (which
  accepts both spellings of a halving in the same way — `(base + off) / k` and
  `(base + off) >> s` are the same value for a non-negative dividend, which is
  the premise it already gates on). The graph
  algebra is the kernel's `scale_bound`; `consume.rs` only says which assignments
  were recognised. Both premises are discharged against the state and **neither
  is optional**: `base >= 0` (a negative base reverses the scaling), and a
  **constant** ceiling on `base` low enough that `base * k + c` cannot wrap.
  Multiplication wraps to a *negative*, which is the opposite of what the
  transfer asserts, and nothing downstream catches it — a wrapped index satisfies
  any `idx < len` it is later paired with, precisely because it is hugely
  negative. So the ceiling premise is a soundness gate, not a precision one, and
  it needs its own deeper query budget (`REL_PRODUCT_CEILING_HOPS`) because that
  chain runs all the way out to κ0 rather than stopping at a length term.

  The constant it reaches for is the **container-size ceiling**: a class whose
  recognised `.size()` accessor returns `i32` cannot report a size above
  `i32::MAX`, so an index proven `< recv.size()` is thereby `< 2^31` and a `2*i+1`
  on it demonstrably fits. That ceiling is injected per node beside the
  `cs_floor` (`flow.rs`), being the same kind of type-level fact.

  The motivating shape is the sift-**child** `l = 2 * i + 1`, whose premise
  `i >= 0` comes back round the loop *from the child itself* — so the transfer
  alone settles nothing, and the cycle is closed by proposing `κ0 − i <= 0` as a
  loop invariant (`whole_program::propose`, restricted to the bases of a scaling
  or quotient — everywhere else the lower bound already has two sources and a
  candidate that re-proves a known fact still costs a full fixpoint round).

A third recovery lives at the **merge**, not the transfer. A loop that maintains
`idx < len` (or `size <= recv.size()`) only *transitively* — the bound routes
through κ0, a counter chain, or the `ContainerSize` bridge rather than a stored
`idx − len` edge — loses it at the sparse per-edge join. Two mechanisms pin it: a
universal **container-size floor** `κ0 − ContainerSize <= 0` injected per node
(`flow.rs::cs_floor`, sound because a size is never negative), and a **targeted
pre-meet materialisation** (`meet_states_closing`) that, at every real merge,
queries each `idx − bound` pair and `tighten`s only the proven (`q <= 0`) edges
into each incoming state *before* `Dbc::join`. The `bound` ranges over every
length flavour (`KeyMap::bound_keys`: `Len` / `FieldLen` / `ContainerSize` …), not
just container sizes, and the `idx` side (`Cfg::index_keys`) is the set of
counter-carried bindings — those guarded against a bound, plus every quotient /
product / shift / rebind target that feeds one — so a plain-array counter
recovers exactly as a container size does. The **lower** half `κ0 − idx` is
pinned by the same mechanism and for the same reason: on the path where
`smallest = l` the fact is stored against `l` and reachable only through the
equality, while on the path where `smallest = r` it is stored directly — two
spellings, no common key, dropped. Cost is `O((idx+bound)·hops)` confined to
merge nodes — not the transfer-every-node close-over that regressed compile time.

This closes the **per-statement CFG-granularity wall** on the dijkstra sift loop.
The counter advances by a *rebind* `i = parent` (`parent = (i - 1) / 2`), not a
linear `i = i - 1` (which the `shifts` transfer already carries). Each statement
is its own CFG node, so the rebind's `forget(i)` severs the transitive
`parent → i → len` chain the sparse merge cannot then recover. The kernel
`eliminate_key` projection — marked per rebind in `cfg.rs::seed` (`Payload::
projects`) and applied in the transfer before the kill — composes `parent ≤ len`
as a *direct* edge first; the generalised merge closure then keeps `i − len`
across the loop header. Both halves are necessary; either alone leaves the access
checked (locked by `relational_sift_rebind_{covered,uncovered}` + the IR guard).

### The dataflow → fault-elision bridge

The recovered proof is consumed by the conditional-fault elision
([`conditional-fault-elision.md`](conditional-fault-elision.md)), whose syntactic
guard-walk cannot see a bound established only in the dataflow. Per `recv.get(i)`
/ `recv.set(i, v)` call node, `relational::run` harvests the nodes where the
converged state proves `0 <= i < ContainerSize(recv)` into
`HirProgram::discharged_faults` (a side-table mirroring `nonneg_values`:
written here, read by `fault_lower`, rebuilt each compile, not serialised). The
field is named for the general mechanism, not for container accessors: any callee
that faults only under a relational guard qualifies.
`fault_lower::discharged` treats a node in the set as a complete upper+lower
proof and retargets the call to the raw access — sema stamps the fact, the
consumer reads it (CONV-001), never re-deriving the dataflow.

The projection onto the call nodes themselves is `relational::fault_stamp`:
it takes the harvested set and writes `CallFaultDisposition::DischargedByRelation`
onto each call it names, leaving every other call at the fail-closed default.
Keeping the verdict on the node as well as in the side table is what survives a
copy — a keyed entry does not follow a cloned subtree, and `inline_trivial` /
generic instantiation renumber what they copy, so a discharge held only by node
id would silently revert to "not proven" (safe) or attach to an unrelated node
(not safe) after a copy.

### The same discharge, read for its width consequence — `width_stamp.rs`

`size_ctx::call_record` admits an index actual `X as TP` only after gating
`TP >= the receiver's size width`, and the solve above then proves
`0 <= X < ContainerSize(recv)`. Composed with `size_ceiling` — the accessor's
declared return width, so `ContainerSize(recv) <= 2^(w-1) - 1` — those give
`0 <= X <= 2^(TP-1) - 1`: the truncation `X as TP` keeps its operand's value.
`relational::width_stamp` writes that on the cast as
`HirCastExpr::narrowing_fit = SignedValue`, and codegen emits `trunc nsw`, which
lets LLVM fold the `sext (trunc x)` round trip a narrow API forces on its
callers. Measured at `-O0`: `dijkstra_heap` 4 of 14 truncations carried `nsw`,
now 11; `graph_bfs_hashset` 9 of 10, now 10.

The premise is **not** "a length fits in `i32`" — `ArrayList.len` is declared
`i64`. It is that `size_ctx` equates `recv.size()` with the term
`ContainerSize(recv)`, an equation every `Elided` this engine has ever stamped
already rests on. If it fails, the program is already performing an unguarded
out-of-bounds access, and the marginal harm of the `nsw` is turning a wrong value
into poison in a program that is already writing out of bounds.

The witness carries its provenance (`Stamped<NarrowingFit>`) because two passes
write the field from premises that cannot see each other: `range` proves a
*value* premise and rewrites its verdict every round, negative answers included,
while a *width* premise holds for values the interval domain routes to ⊤ because
they came out of memory. `range::carry::narrowing_fit` therefore rebuilds only
its own verdict. What that exclusion protects is visible in `strmap_intensive`,
whose unstamped truncations are SipHash digests cut down on purpose: a rise there
would be a miscompile, not a win — which is why a truncation outside the index
slot of a discharged bounded-accessor call is never in the set.

---

## 4. Class invariants — `invariant.rs`

A container's `self.keys[slot]` rests on facts no *local* analysis proves. This
is a two-stage engine, computed per class (`class_invariants`), **compute-only**
(nothing here stamps HIR).

**Inference** runs the field-term dataflow over the constructor and reads the
field-to-field relations proven at its exit — the candidate set (`field_edges`).
Because the query is transitive, `mask == cap - 1` (via the ctor argument `n`) is
captured even though `n` is not a field. Each pair also yields a **widening**
candidate `hi <= lo` (`c = 0`) alongside the tight bound, so a relation that
holds loosely across a growing field (`len <= cap`, not the ctor's `len <= cap - 8`)
is available to check.

**Verification** (`verify`) is an assume-guarantee fixpoint: a candidate is kept
only if *every* method re-establishes it at *every* exit, assuming the current
set at entry and re-injecting it after each `mut self` barrier (a sibling call,
inductively assumed to preserve it). A method that never **rebinds** a field the
invariant names is skipped wholesale — which lets a container verify despite a
`get`/probe loop the CFG cannot model. An unmodellable rebinding method drops
only the edges naming a field it rebinds. Sound by omission.

> **Load-bearing detail:** `rebound_fields` must walk `body.result`, not just
> `body.stmts` — sema parks a block's last statement (`self.len = self.len + 1`)
> in the tail. Missing it leaves a rebinding method unverified, so a
> constructor-only relation (`len == 0`) survives as a *false* invariant
> `len <= 0`. Locked by
> `test_tail_statement_rebind_is_verified_so_no_false_nonpositive_invariant`.

**Consumption** (Stage 2, `consume.rs`) seeds the verified set into each method's
elision dataflow (interning the terms — a field only read inside a product like
`self.cap * loadNum` is otherwise never interned, so its edge would not seed) and
re-injects it after every barrier. The masked-index chain then composes:
`slot <= mask <= cap - 1 < cap == keys.length`.

**The enabling contract — field-write privacy (E0004).** Inference/verification
only observe the class's *own* constructor and methods, so a verified invariant
holds only if nothing *outside* the class can store to the fields it names. A
class field is `private` by default (`pub` opts out); the field-access **and**
field-write paths both enforce it (`enforce_field_visibility` in
`hir_builder/expr/access_grp/{access,lvalue}.rs`), emitting E0004 when the owning
class was not declared in the current module. So an external
`map.mask = 100000000` — which would drive the elided `keys[h & mask]` out of
bounds while the engine trusts `mask == cap - 1` — cannot exist, and the class's
own code is the *complete* set of writers — **with one caveat**: verification
only models a same-class method it can analyse. A same-class **`async` / `native`
/ generic-template** method is skipped by the fixpoint, so
`externally_written_fields` treats its field rebinds exactly like a foreign
store (an `async fn evict() { self.cap = 0; self.mask = -1 }` would otherwise
break `mask == cap - 1` invisibly and elide `probe`'s masked read — a silent
OOB). Locked by `test_async_same_class_mutator_drops_the_invariant`. This rests on the visibility being
carried end-to-end: `HirField.visibility` (from the AST `StructField`) is exported
in the stdlib metadata (`export_fields`) and rebuilt on monomorphisation, so a
stdlib container's `cap`/`mask` are as private in user code as in their own
module. Without this, the whole class-invariant tier — read path and write path
alike — is unsound. Locked by
`compile_fail/classes/private_field_stdlib_container_write.axle` (was a SIGSEGV)
and `compile_pass/oop/private_field_same_class_write.axle`.

## 5. The positivity tier (write path) — `positivity.rs`

The SwissTable **read** path proves `cap >= 1` locally: `get`/`containsKey`
probe under `while (probed < self.cap)`, and `probed >= 0` gives `cap >= 1`,
hence `mask == cap - 1 >= 0`. The **write** path (`put` / `__insertRaw` /
`HashSet.add`) probes under `while (true)` with no capacity guard, so `cap >= 1`
must be a **class invariant**. The per-method verifier drops it because the only
rebind, `__rehashInto(newCap)`, sets `cap = newCap` from an unconstrained
parameter.

`positivity_invariants` recovers it by an **assume-guarantee fixpoint with
argument preconditions**: assume `cap >= 1`, then discharge, at every call site,
that the argument bound to the rebinding parameter is itself `>= 1`. The call
sites are enumerated by `positivity_discharge.rs`; `positivity.rs` owns the
fixpoint and the `>= 1` proof itself. The constructor is the unconditional base
case. Only `cap >= 1` is produced — `mask >= 0` follows from it plus the verified
`mask == cap - 1`.

**A mask copied into a local counts.** `close_masks` wanted the AND's operand to
be `self.<field>` syntactically, and a container routinely writes
`let m = self.mask; … h & m`. Either operand is now a candidate — `X & M` lies in
`[0, M]` for any `X` once `M >= 0` — and the copy's equality edge (`m == self.mask`,
seeded by `seed`) is what carries the floor across. That same edge is what a
rebind of the field kills, so a stale alias severs the chain instead of outliving
it. On `strmap_intensive` this is the difference between 26 and 11 `panic_oob` at
`-O0`.

**A factor decided in a local counts.** `HashMap.put` grows by
`self.__rehashInto(self.cap * factor)`, where `factor` is a local a preceding
`if` sets to 4 below a size threshold and 2 above it. Read as a literal shape
that product is unproven, and the consequence is total: `cap` loses its floor,
`mask == cap - 1` bounds nothing, and every masked index in the class keeps a
check — a growth policy rewritten with no behavioural change, silently paying for
it. `positivity_local::every_written_value` closes that: a local is `>= 1` when
**every** value the body can store into it is, which is flow-insensitive by
construction (no ordering of the writes can break the floor) and bounded by
`MAX_LOCAL_HOPS`. It declines — leaving the field unproven, so the check stays — whenever the set
of stored values is not enumerable from the body alone: the local's address is
taken, its value is mutated in place (`+=`, `++`), it is captured into a closure
environment or a lambda is present at all (both bodies live outside the block), or
it has no initialised declaration. The two channels that hand a local's storage to
unreadable code — taking its address and capturing it — are refused
*structurally*, not by reasoning about which `CaptureMode`s exist today. Locked by
`relational_growfactor_ir` against `relational_growfactor_local_{covered,zero}`,
where the control's `factor = 0` branch is *unreachable at runtime*: what the
pair separates is what can be proven, never what is computed.

**The enabling contract — every incoming edge is a listed one.** The discharge is
sound only if *every* call into the rebinding setter is enumerated, and that is a
property of the program's call graph, not of the method's name:
`hir_analyses::enumerated_calls` answers it — a final binary in view, no
descendant re-declaring the name, no trait slot the method fills, and no `FnValue`
/ closure / `address_taken` entry naming it. `rebind_keeps_positive` bails unless
that holds, and `positivity_discharge` then scans **every** function and lambda in
the program, not the class's own methods.

So a *public* grow helper reached only from inside its own class
(`StrMap.rehashInto(self.cap * 2)`) discharges, while a setter with one listable
call passing `0` does not — which is the fact that was wanted all along. The
`__`-privacy reading (E0519 confines the callers of a `__` method) was a sufficient
condition standing in for the necessary one, and it cost every user-written
container its floor. Locked by `relational_positivity_public_setter_{covered,
uncovered}`, whose two samples now differ only in the *argument* one call site
passes, and by `tests::enumerated_calls` on the four exclusion reasons.

Privacy is a **stamped HIR field**, not a re-parse of the name:
`HirFunction::visibility` is materialised once at build by `HirFunctionBuilder`
via `Visibility::of_member_name` (a `__`-prefixed simple name ⇒ `Private`), and
`is_private()` reads it — the "sema stamps, analyses read a field" contract
(CONV-001), mirroring `HirField::visibility` and the move `HirFunctionKind` made
off name-reparsing. The convention's enforcement point stays
`hir_builder/expr/dispatch/calls/method.rs::check_private_method_access` (E0519 on
an external `map.__rehashInto(0)`), so the class's own methods are the *complete*
call-site set. Without either the field or the gate, the positivity tier is unsound.

## 5b. Reading what the engine decided — `AXLE_REL_TRACE=1`

The trace reports every stage that can silently give nothing:

| line | says |
|---|---|
| `inv T<class> <stage>: n -> m` | how many invariant edges survived the ctor inference, the assume-guarantee verify, positivity, the external-write retraction and the address-escape retraction |
| `inv T<class> cand <edge>` / `inv T<class> publish <edge>` | the raw edges in and out — a count alone cannot say whether the *one* edge an access needs is among them |
| `inv T<class> positivity seeds=… kept=…` | the fields offered as `>= 1` and those that survived; an empty `kept` disables every masked-index elision in the class while the relational counts still look healthy |
| `bounds <fn> #seq n<node> … upper= lower= => ELIDED/kept` | the decision at each access, by half — a missing length relation and a missing floor on the index are different bugs wanting opposite fixes |
| `bounds <fn> #seq n<node> no lifted state` | the access the solver never reached, so no obligation was posed at all |

The bounds decision is asked through `axle_sema_kernel::bounds::verdict` rather
than `discharge`. The two are the same question — `discharge` *is*
`verdict(..).proven()` — so the trace costs the decision nothing and keeps the
reason, which the boolean drops.

## 6. Soundness discipline

Eliding a guard whose bound is not proven is an out-of-bounds access, so every
rule keeps the check when in doubt: an undischarged relation is dropped, an
unmodelled statement bails the function, a non-converged fixpoint elides nothing,
and the pass only ever writes `Elided`. `close_masks` / the positivity discharge
add a bound *only* when the state genuinely proves the precondition. The
anti-OOB integration corpus (`axle_cli --test integration`) runs the compiled
binaries — a wrong elision surfaces as a SIGSEGV / bad exit code, not a silent
green.

**Mutation detection covers self *aliases* and non-`self` receivers — on both
the call-barrier AND the direct-store path.** A mutation reaches `self`'s fields
not only through a syntactic `self.f = …` but through a self-alias
(`let r = self; r.f = …`) or another instance of the same class (the invariant
is assumed for *every* instance). `cfg.rs` precomputes the self-alias set
(`extract::self_alias_locals` — locals transitively bound to `self`,
over-approximated since an over-kill only keeps a check) and applies it
*symmetrically*: (1) a **call** passing a self / alias is a barrier
(`contains_field_barrier`); (2) a **field store** through self / a self-alias
seeds the relation (`lvalue_term`) while a store through *any* bare-local receiver
also **kills** it (`lvalue_binding`) and marks the method a rebinder
(`rebound_fields`), so an aliased or other-instance mutator is never wrongly
*skipped* by `verify`. Missing either path leaves a false invariant alive across
a mutation — a **reproduced silent OOB** (`let r = self; r.mask = huge`). Locked
by `test_self_alias_call_is_a_field_barrier_but_only_when_alias_tracked` and
`test_aliased_self_field_store_drops_the_false_invariant`.

**The grow tier requires a `self` receiver and a barrier-free helper.** A
capacity-doubling call `self.__growTo(self.cap * k)` drives the transfer only
when the receiver (`args[0]`) is `self` — a same-class `victim.__growTo(self.cap
* 2)` grows `victim`, not `self`, so stamping `t < self.cap'` would be false. And
a grow helper is validated only when its body has no self-receiving call
(`extract::body_has_field_barrier`): a sub-call could rebind a buffer the
direct-store scan never sees, leaving the transfer's exclusion set unsound. The
Pattern-B guard-discharge's reassignment gate also drops a guard term whose
address is taken (`&q`), not only one directly reassigned — `*p = …` through the
escaped pointer would otherwise change it behind the guard.

**The interprocedural size entry-fact fails closed on a mutable world.** The
`n <= recv.size()` a callee assumes at entry (`interproc_fault::entry_facts`)
holds only under a **closed world** — `main` present and no
`HirCallTarget::Indirect` *or* `TraitMethod` call anywhere (a trait call resolves
via vtable to the same callee yet escapes `collect_call_sites`, so an
un-enumerated caller could pass a violating `n`) — and only when *every* site
establishes the bound. It is consumed only for a **non-shrinking** parameter
(`is_non_shrinking`): the loop header re-checks `i < n` against the *fixed* entry
`n`, never a live `recv.size()`, so a body that shrinks `recv` (`clear` / `pop`,
an `Unknown` size-effect) could drop `recv.size()` below `n` on a later iteration
and read past the end. A parameter reassigned or address-taken in the body
(`mutated_or_addressed_params`) drops the fact too. Locked by
`relational_interproc_fault_{shrinking_loop,trait_escape_uncovered}` and the
run-corpus `_reassigned_uncovered` tripwire.

**Machine arithmetic wraps, and the i128 domain stays sound over it.** Axle
integer `+`/`*` are two's-complement **wrapping** (no trap, no `nsw`), while the
domain reasons in i128. A wrapped operation can only break an edge in its
*lower-bound* direction — `wrap(a + c) − a ≤ c` still holds, but `a − wrap(a + c)
≤ −c` can fail once `a + c` exceeds `i64`. That never yields a wrong elision,
because eliding `arr[idx]` requires proving **both** `idx ≥ 0` *and* `idx < len`
at the *same* access, and `len` is a real array length: it is bounded by
allocation success, since `malloc<T>(n)` aborts (checked `umul`/`uadd`, or the
allocator on OOM) the moment `n·sizeof(T) + header` is unrepresentable or
unsatisfiable. So on any execution reaching an elided access `idx < len < 2^48`
— far below the overflow threshold — the arithmetic that produced `idx` did not
wrap, and the wrap-vulnerable lower bound is validated by the upper bound the
elision already demanded. The write-path `cap ≥ 1` discharge inherits this: it is
consumed only through `mask ≤ cap − 1 < cap == keys.length`, so a doubled
capacity that would overflow `i64` is precisely one whose backing `malloc(cap)`
aborted first — the corrupted value never reaches an access.

The one place this co-bound argument does **not** apply is the separate
[`nonneg`](../../../../crates/2-sema/axle_sema/src/hir_analyses/relational/nonneg.rs)
lower-bound witness: a local it proves `≥ 0` is trusted at runtime with **no
upper co-bound** (it feeds e.g. `probed ≥ 0 ⟹ cap ≥ 1`, where `cap` is
unbounded). So `nonneg` admits only overflow-safe forms — `/`, `%`, `&`, a
non-negative literal, `arr.length`, and the self-induction step `slf + c` (a loop
counter). A general `a + b` or `a * b` is **rejected**: with large inputs it
wraps to a negative in one step, and the wrapped index passes the runtime
`< len` guard while its statically-elided `≥ 0` is exactly what the wrap violates
— a reproduced OOB. For the same reason `nonneg` must scan the **block tail
expression** (`body.result`), not only `body.stmts`: a demoting write parked in
the tail (`{ …; i = i - 100; arr[i] }`) is a definition site, and missing it
leaves `i` wrongly proven `≥ 0` — the elided lower bound over a negative index.
Locked by `test_nonneg_locals_excludes_a_local_demoted_in_the_block_tail`.

---

## 7. The `ArrayList` `size <= cap` tier — verified *and* consumed

`ArrayList`'s `data[self.len]` / `data[i]` accesses rest on `len <= cap`, a
relation between two *mutable* fields. It is **not** closable in a pure
difference-bound domain: `ArrayList` doubles capacity (`cap = cap * 2`), and a
multiplication's result differs from the old value by `cap` (a *variable*), not
a constant — so no `cap`-involving invariant survives the grow. Closing it needs
a **cross-method-validated grow transfer**: at `self.__m(self.F * k)` where the
helper `__m` rebinds `F` from that parameter, and the pre-state proves `F >= 1`,
every `t <= F` becomes `t < F'` (since `F' = F * k >= F + 1`), *excluding* the
fields `__m` also rebinds (`data.length' == cap'`, not `< cap'`, else the state
is poisoned).

The transfer is one of **five** pieces:

1. **Grow transfer** (above) — sound only when it *excludes* the fields the
   helper also rebinds.
2. **Widening candidate** — `field_edges` also emits `hi <= lo` (c = 0), so the
   loose `len <= cap` (not the ctor's tight `len <= cap - 8`, which `add`
   breaks) is a candidate. Both entry-seed sites **tighten** (min) rather than
   `Dbc::set`: an overwriting seed would let the looser `mask <= cap` clobber the
   tighter `mask <= cap - 1` by arrival order, silently breaking every read-path
   query.
3. **Field-only bound-shift** — a self-referential `self.len = self.len + 1`
   shifts `len`'s bounds by `+1` (`len < cap` → `len + 1 <= cap`) instead of
   killing them. **Must be field-only**: a *local* loop counter (`pos = pos + 1`
   under `while (true)`) shift-loosens forever and never converges (and needs no
   shift — nonneg + the guard bound it).
4. **`len <= newCap` precondition discharge for `__growTo`
   (`grow_precondition.rs`)** — `__growTo` rebinds `cap = newCap`
   from an unconstrained param, so it re-proves `len <= cap` at exit only under
   the precondition `len <= newCap` (its copy loop `data[i] = old[i]`, `i < len`,
   into the `malloc(newCap)` buffer). Assumed at entry iff *every* call site
   discharges `len <= arg`, by two patterns: **scaled** — `arg = self.cap * k`
   (`add`) ⟹ `len <= cap <= cap*k` (`cap` positive); **guarded** — `arg = q`
   under `if (q > self.cap)` (`reserve`) ⟹ `len <= cap < q`. A `seen == ok`
   count (every target call vs the ones positively discharged) makes a call the
   walk cannot reach fail the whole discharge. **Soundness gate (visibility):**
   the discharge trusts that the class's own methods are the *complete* call-site
   set — true only for a **private** helper (E0519 forbids an external call), so
   `invariant.rs` assumes the precondition only when `f.is_private()` (the stamped
   `HirFunction::visibility` field, never re-derived from the name). A *public*
   method matching the grow-helper shape is reachable from outside with an
   arbitrary `newCap` (`v.growTo(0)` shrinking the buffer under the live length),
   so its precondition is unverifiable and is dropped — a kept check, never a
   wrong elision (a silent OOB otherwise). This mirrors the positivity tier's
   identical gate (§5). Locked by `test_grow_precondition_verifies_len_le_cap_
   {for_add_only_vector,with_guarded_reserve}` and the e2e
   `relational_grow_precondition_{covered,uncovered}` (private vs public helper).
5. **Guard-aware positivity for `reserve`** (piece 4's guarded pattern needs
   it): `all_call_sites_discharge` (`positivity.rs`) accepts an argument `q`
   dominated by `q > self.<positive field>` (`q > cap >= 0` ⟹ `q >= 1`), so
   `reserve`'s unconstrained `capacity` keeps `cap >= 1`. **Soundness gate:** Axle permits reassigning a non-`mut` param, so
   both guarded discharges drop a guard whose term is reassigned in the method
   (`extract::reassigned_terms`) — else the guard proved `q_old > cap`, not the
   value passed. Locked by `test_grow_precondition_rejects_reassigned_guard_term`.
   **End to end.** Piece 4 *verifies* `len <= cap`; the consumption side
   *elides*. `bare_term` / `len_term_of` carry the
   self-rooted `Field(i)` / `FieldLen(i)` terms **and** their place-rooted
   `PlaceField` / `PlaceFieldLen` generalisations, so a guard `i < self.len` (or
   `i < arr.count` on a parameter / local) seeds `i − Field(len) <= −1`, which the
   kernel `close_over` composes through the verified `Field(len) <= FieldLen(data)`
   invariant into `i − FieldLen(data) <= −1` — and `self.data[i]` (recorded with
   `FieldLen(data)` as its length key) drops its check. Guarded by
   `relational_bound_ir::relational_class_invariant_elides_field_backed_array_index`
   and the sample pairs `relational_{fieldlen,placefield,placefield_local}_*`
   (covered elides, the no-upper-guard control keeps the trap).

Pieces 1–5 (invariant side) and the consumption last mile are all in force. The still-open
container internals (the SwissTable `meta` mirror) are tracked in
[`../../../roadmap/README.md`](../../../roadmap/perf.md) §6.4.

### Where the tier stops: the constructor decides

The whole chain rests on `cap >= 1`, and **that is the constructor's to
establish**. A literal capacity (`self.cap = 8`) gives it for free. A capacity
taken as a parameter does not, and there the checks are **kept — correctly, not
missed**: a class that stores `self.cap = c` unguarded really is out of bounds
at `new C(0)`, because `put` sees `len >= cap`, grows to `0 * 2`, and stores
into a zero-length buffer. The runtime guard catches it, which is precisely the
guard the analysis must not drop.

A class that clamps its own capacity (`if (n < 1) { n = 1; }`) carries the
invariant through the parameter and elides everything the literal spelling does
— including the rehash copy loop `oldKeys[s]` under `s < oldCap`, whose bound
exists only as `oldCap == cap == keys.length == oldKeys.length` across a rebind
of *both* fields it was captured from. That shape needs no separate mechanism:
`seed.rs`'s array-alias length equality supplies the last link and
`eliminate_key` + `Payload::projects` materialise the retired ones before the
rebind kills them.

Pinned by `relational_ctor_capacity_{covered,uncovered}` +
`relational_bound_ir::relational_ctor_capacity_positivity_carries_through_a_constructor_parameter`,
which measures the boundary rather than a tier: both samples run and return 55,
and the control's surviving traps are the correct answer.

Measured and **not** landed: seeding `count >= 0` from `malloc<T>(count)` (sound
— the emitted allocation aborts on a negative count) moves nothing here or on
`dijkstra_heap`, because what the chain lacks is `>= 1`, not `>= 0`.

## 8. The interprocedural tier — entry facts, and the one wall left

A function's **entry facts** are one `Dbc` over its canonical interface keys
(`interface.rs`: κ0, each parameter, its physical `Len`, its logical
`ContainerSize`, at fixed positions so a stored summary outlives the `KeyMap` it
was computed in). `interproc_fault::entry_facts` builds it as the kernel
`intersect` of what each call site proves about the actuals — what *every* caller
guarantees. `fault_lower/guard.rs` then **queries** it: a local guard
`i < Param(n)` composes with any `Param(n) ≤ ContainerSize(Param(r))` the store
carries into the retargetable `i < recv.size()`.

The store is general on purpose: it carries a relation over canonical interface
keys and nothing else. The codegen metadata for reading a length is a separate
type lookup (`RecvMeta`), deliberately kept off the carrier — weld the emission
shape onto the fact and the tier can express exactly one relation between exactly
two container-shaped parameters, so every new kind of relation costs a new
carrier.

Three fail-closed gates: a **closed world** (a `main`, and no `Indirect` /
`TraitMethod` call, which would reach a callee through a vtable while escaping
the call-site scan); **every** site must establish a relation, since a site the
harvest never reached contributes ⊤ and empties the meet; and a parameter the
body reassigns or address-takes, or a container it can **shrink**, has its whole
interface key group `forget_keys`-ed — a projection, so the gate constrains every
fact the store carries rather than one relation.

### The dijkstra wall

The heap `set`-path index throws in `dijkstra_heap` do not elide. The reason is
exact, and it is *not* a missing merge pin:

1. `main`'s outer loop maintains `hsize ≤ heap.size()`. Its base case holds
   (both are 0 before the loop), but the body pops (`hsize = hsize - 1`) and
   pushes through a call that forgets the container size, so the back edge
   arrives proving nothing and the header meet drops it.
2. Re-establishing it at the back edge needs `heap_push` to prove
   `size < h.size()` **at exit**.
3. `heap_push` proves that only under its **entry precondition**
   `size ≤ h.size()`. The `else` branch is entered under `size ≥ CS` and appends,
   giving `CS' = CS + 1`; so `size < CS'` holds iff `size ≤ CS` — the entry
   precondition itself. Without it `size` may be arbitrarily larger than the size
   and one append does not catch up.
4. That entry precondition holds at the pre-loop call site and, at the in-loop
   one, **only under (1)**.

So the cycle spans two *kinds* of fact — a loop invariant and an entry
precondition — and closing it needs both assumed at once. A per-function
co-inductive pass cannot: it enumerates loop invariants only, proposes the right
candidate at `main`'s header, and correctly fails to verify it, because the
callee summary it depends on is not in its candidate set. Nor does any partial
version help: by (3) a summary tier without entry preconditions proves nothing
here, and an entry-precondition tier without the loop invariant never gets the
in-loop site to discharge. (Measured: 12
candidates proposed in `main`, 4 in `heap_push`, 0 verified.)

The engine that closes it is **one greatest fixpoint over a candidate set mixing
both kinds**, where a round re-solves every function with all active candidates
in force and each candidate is checked where it must hold — an entry
precondition at every call site, a loop invariant at the back edge. Under that,
both survive: (1) verifies given `heap_push`'s summary, and (4) verifies given
(1).

That engine is **`whole_program.rs`**, and it ships. A round seeds each
function's entry with its active preconditions and its headers with its active
loop invariants, solves, derives each function's exit summary over the canonical
interface keys, solves again with those summaries instantiated at the call sites,
and checks every candidate where it must hold. The kernel
[`assume_verify_loop_invariants`] drives the descent.

Three details are load-bearing, each paid for:

- **A loop invariant is assumed on its back edges only** (`flow::meet_at`, which
  the kernel's forward solver enables by handing the meet each incoming state
  paired with the predecessor it came from). The entry path stays an independent
  reading, so the base case cannot restate itself — and a *nested* loop's base
  case can still use the enclosing loop's invariant, which it must.
- **Proposal is demand-driven**: the `(index, bound)` pairs a body actually
  consults, scoped to the loop containing the access. Asking instead what some
  caller already nearly proves cannot work — in a genuine cycle *nothing* proves
  the relation until the callee's summary lets the caller's invariant close, so
  the candidate would never be offered.
- **Proposal is a cost filter, never a soundness one.** It runs off a single
  plain solve, and a proposal past
  [`REL_MAX_WP_CANDIDATES`](axle_common::limits::REL_MAX_WP_CANDIDATES) is
  dropped wholesale (traced, never silent), so a program that gains nothing pays
  almost nothing.

Guarded by `tests/relational_whole_program.rs`: a single-loop cycle and a
nested-loop cycle each verify both kinds of fact together, and two tripwires —
a counter advancing twice per append, and a helper that never grows — verify
**nothing**. Both tripwires redden if the inductive step is skipped.

`dijkstra_heap` closes on exactly the intended chain: `size <= h.size()` at the
entry of `heap_push` **and** `heap_pop`, `hsize <= heap.size()` at both of
`main`'s loop headers, `size <= CS` carried through the sift loop, and the sift
index bounds — 12 facts verified in 5 rounds, from 76 candidates. Its
`__axle_throw` count falls from 12 to 7 while `axle_panic_oob` stays at **14**:
moving the latter would mean eliding a check the engine has no proof for, so the
pair of numbers is the guard, not the first alone.

Two things had to hold for that, and each was a real defect:

- **A widened state must keep its assumption.** `MapLattice::widen` drops keys
  absent from the previous round, which silently discarded the injected
  co-inductive assumption — the whole tier verified nothing on `dijkstra_heap`
  until the header's assumed edges were re-asserted after widening.
- **The candidate set must be small enough to be affordable.** A loop invariant
  is proposed only when the loop *invalidates* its bound (an invariant exists to
  survive an invalidation; a bound the loop never touches is already carried),
  and the interface-derived invariants are derived from the entry candidates
  actually proposed rather than from every expressible interface pair.

The cost is proportional to the gain and confined to programs where the tier
fires: with a release compiler `dijkstra_heap`'s relational phase goes 3.7ms →
38.5ms (total compile 0.11s → 0.14s), while a program proposing no candidate is
unaffected.

What remains on `dijkstra_heap` is the 14 `axle_panic_oob`, and not all of it is
reachable. The six inside `ArrayList` itself are elidable in principle but must
be elided **when the stdlib is built** — the containers are pre-monomorphised
into `stdlib.bc`. `adj[slot]` / `wgt[slot]` need the CSR invariant
`off[u] + cursor[u] < off[u+1]`, which is outside a difference-bound domain. And
`dist[node]` where `node = packed % 1048576` indexes `dist : i64[500000]` is
**not soundly elidable at all**: the mask is wider than the array, so proving
`node < 500000` would mean tracking that every `packed` was built as
`nd * 2^20 + v` with `v < N`, through a round trip in the heap. Eliding there
would be an out-of-bounds access, not an optimisation.

## 9. Measured limits

A sweep of the 110-module `-O0` corpus settles each of these. They are recorded
here rather than in the open-work ledger because none of them is work: they are
the reasons three plausible next steps are not.

### The remaining gap is the upper half, not the composition

The obligation `0 ≤ idx < bound` is stated once, in
[`axle_sema_kernel::bounds`](../../../../crates/2-sema/axle_sema_kernel/src/bounds.rs),
and discharged from the interval and difference stores **together**, so a half
proven by either closes. With that in place the failures could be counted by
half. Of the 861 obligations the pass poses across the corpus:

| upper | lower | count | reading |
|---|---|---|---|
| ✓ | ✓ | 224 | elided |
| ✗ | ✓ | 56 | index has a floor, no relation to the length |
| ✓ | ✗ | **3** | index below the length, no floor |
| ✗ | ✗ | 578 | the state relates the index to nothing |

Three. Feeding the solver richer *per-value* facts — exporting `range`'s
intervals into its interval store, say — can only ever address that column. The
56 want a **length relation** the local engine cannot derive, and the 578 are
accesses whose index the domain does not track at all. Neither is a composition
failure, which is what the kernel module was built to rule out.

### Not locally recoverable

- `dist[node]` / `off[node]` where `node = packed % 2^20`: the mask is *wider*
  than the array `N`, so no mask bound helps.
- The CSR `adj[k]`: needs prefix-sum monotonicity `off[i] ≤ M`.
- The lru intrusive-list slot ids.

Each needs a whole-program **data**-invariant facility — a fact about an array's
*contents* — which the local engine deliberately lacks.

### `loop_bounds_hoist` is gated by the call, not by the receiver type

Widening `loop_bounds_hoist::keys::is_array` does not help. The theory it would
rest on — that the receiver has lost its `Array` marker by the time the pass
runs, so real arrays are never recorded as candidates — is false in both
directions. Measured over 706 accesses reaching `note_index`: **not one** access exists
where a lowering-time stamp knows a length the type has lost, and 94 exist where
the stamp is the *stricter* of the two. The type still says `Array` at that
point in the pipeline.

What blocks dijkstra's CSR relax loop is `has_call` — `heap_push` in the body
means any array could be reallocated through an alias — and every `Checked`
access left in that loop is indexed by a *non-induction* variable, which the
hoist is structurally unable to cover whatever the receiver gate says. Lifting
it needs an alias oracle, not a wider gate.

[`HirLenSource`](lowering-stamps.md) exists for a different reason: codegen must
not derive a length source from `receiver.ty` (CONV-001). It cannot widen this
gate, and was measured before being wired for anything else.

### An alias oracle does not pay for its risk here

The three coarse call vetoes were instrumented and swept:

| Site | Refusals blamed on the call gate | Actual ceiling |
|---|---|---|
| `licm::body_writes_memory` | 583 loops | **0 statements** |
| `loop_bounds_hoist::has_call` | 8 loops | 8 |
| `call_effects::preserves_caller_locals` | 2264 calls (65%) | **−8 IR lines / 110 modules** |

The two large numbers are traps. LICM's load/pure-call arm admits **one**
statement across the whole corpus and all six `tests/programs`, veto or no veto —
what constrains it is the candidate surface (`is_hoistable_load` excludes
`Index` and `Deref` as trapping), not the veto. And answering
`preserves_caller_locals` as a perfect oracle would moves 13 of 110 modules by
−0.02% of IR at `-O0`, where that fact is worth the most.

An oracle may still be needed for optimisations not yet built (`!invariant.load`
on immutable fields, `noalias` on disjoint `borrow<T>` params). That is a
different bet: the optimisation and the oracle would both have to be built
before either could be measured.

### Allocation relationships the HIR does not carry

`HirAllocStrategy` decides how *one* allocation is made; one relationship
between allocations is stamped (`HirMallocArray::supersedes` — the malloc / copy
/ free idiom folding to `realloc`). The others are not, and each has a reason
it stays that way:

- **A buffer superseding another across a scope**, rather than within the single
  statement sequence `realloc_idiom` recognises. An enabler with no consumer: no
  pass takes the reuse / arena decision the stamp would feed.
- **A loop that allocates the same shape each iteration.** Swept over the corpus
  and all six `tests/programs`, exactly **one** in-loop allocation has a
  loop-invariant size — and it is a `StackAlloc`, already an entry-block alloca
  that costs nothing. The other three are `SharedAlloc`s whose size varies. The
  affordable half is also already covered elsewhere — `escape::arena::promote` turns a non-escaping
  in-loop allocation into an `ArenaAlloc` and `loop_arena_scope` stamps
  `arena_per_iteration`, so codegen brackets the body with `axle_arena_mark` /
  `reset_to_mark`: a bump and a pointer reset, not a malloc. Hoisting the
  residue is also not a LICM change, because `drop_insertion` runs in
  `run_blocking_checks()` — **before** the post-check transforms — so the
  per-iteration free is already in the body. Moving the allocation without
  sinking its free frees the buffer on iteration 1 and reuses it on iteration 2.
  It would have to be a paired rewrite, `realloc_idiom`-shaped.

## 10. Files & tests

| File | Role |
|---|---|
| `axle_sema_kernel/src/relational/{mod,tests}.rs` | the difference-bound domain (L0) + its unit/property tests |
| `relational/mod.rs` | entry `run`, `solve` (access elision), invariant assembly |
| `relational/flow.rs` | the forward-dataflow engine — `run_dataflow` + transfer, meet/widen, `node_kills`, `in_state`, `converged_out`, the `cs >= 0` floor |
| `relational/terms.rs` | `Term` (incl. `PlaceField`/`ContainerSize`) / `Rel` / `KeyMap` (the vocabulary) |
| `relational/decompose.rs` | HIR condition → difference constraints (`operand_affine`, `decompose`, `to_edge`) — the policy split out of `terms.rs` |
| `relational/cfg.rs` | structured-HIR → constraint-CFG; the construction-seed for local invariants |
| `relational/{extract,record,seed,nonneg}.rs` | shape extraction, access records, assign seeds, nonneg fixpoint |
| `relational/consume.rs` | Stage 2 seeding + `close_masks` |
| `relational/invariant.rs` | class-invariant inference + assume-guarantee verify |
| `relational/positivity.rs` | interprocedural `cap >= 1` (write path), gated on `is_private` |
| `relational/size_ctx.rs` + `relational/size_effect/` | `ContainerSize` recognition (value-preserving cast peel) + per-call size-effects (`mod.rs` = the effect lattice and its `is_non_shrinking` gate, `derive.rs` = the per-callee derivation) |
| `relational/interproc_fault/` + `fault_lower/` | the interprocedural entry **facts** (one `Dbc` per function, the kernel `intersect` over its call sites) + the `recv.get(i) ?? d` retarget (`fault_lower/guard.rs` = the discharge proof, incl. the `discharged_faults` dataflow bridge) and the `recv.set(i, v)` write channel (`fault_lower/write.rs`) |
| `relational/units.rs` | which bodies are analysed and what each may assume at entry — the tier split and the invariant-seeding filters, both **cost** decisions |
| `relational/{class_invariant,invariant_solve}.rs` | publishing the verified invariants onto `HirProgram::class_invariants`, and the dataflow plumbing the invariant tiers share |
| `relational/accessor_stamp.rs` | recognises each container-accessor shape once and stamps it on `HirFunction::accessor` (`HirAccessor::{Length, BoundedRead, BoundedWrite}`), so the three consumers read a field instead of each walking every body |
| `relational/whole_program.rs` + `whole_program/{keys,propose,sites}.rs` | the greatest fixpoint over loop invariants and entry preconditions together — candidate proposal, per-round solve, summary derivation, verification |
| `relational/interface.rs` | **live**: the interface term set and the canonical key layout every stored summary is written in |
| `relational/cfg.rs` + `cfg/{shape,stmt,expr}.rs` | the constraint-CFG builder, split by responsibility (shape queries / statement lowering / expression spine) |
| `relational/grow{,_precondition}.rs` | grow-helper recognition, capacity-doubling transfer, `len <= newCap` discharge |

Tests: `axle_sema/src/tests/relational_{invariant,consume,interproc,whole_program,write_shape}.rs`
(sema e2e via the real front-end — `write_shape` pins the accessor recogniser
directly, because the proof half and the recognition half fail invisibly through
each other), `axle_cli/tests/integration/relational_bound_ir.rs` (IR guards,
covered < uncovered), and the sample pairs
`tests/samples/compile_pass/optimize/relational_{transitive,stencil,downneighbour,modulo,maskfield,writepath}_*.axle`.
E0519 privacy: `compile_fail/classes/private_method_external_call.axle` +
`compile_pass/oop/private_method_internal_call.axle`.

## 11. See also

### Three-term queries: a sum is asked, never stored

The domain stores `x − y ≤ c` and nothing wider, so a constraint over a **sum**
of two tracked terms is not representable. It is still answerable, because κ0 is
the constant zero and a sum splits into two ordinary differences:

```text
  (a + b) − lo  =  (a − κ0) + (b − lo)  =  (b − κ0) + (a − lo)
  hi − (a + b)  =  (hi − a) + (κ0 − b)  =  (hi − b) + (κ0 − a)
```

Either split bounds it, so the tightest is the min of the two — the kernel
obligation module `axle_sema_kernel::bounds` answers that in `sum_ub` for the
upper half and by the mirrored κ0 split inside `lower_holds` for the lower, both
reached through the single `discharge` / `verdict` entry. `axle_sema` holds no arithmetic for this: `Rec` gains
an optional `shift_key`, and the access asks the same question it always asked in
one of two shapes.

The motivating shape is the SwissTable **meta mirror**. The control array is
allocated `cap + MIRROR` bytes so a wrap-around SIMD group load reads a copy of
the leading bytes rather than running off the end, and every write inside that
first group is mirrored at `meta[slot + cap]`. Proving it needs
`slot + cap < meta.length`, three variables — but the shift stands on both sides,
so `cap` cancels and what remains is `slot < MIRROR`, the guard already wrapping
the write.

Pinned by `relational_shift_cancel_{covered,uncovered}` and six kernel tests, one
of them the property against the brute-force oracle over every ordered triple of
a small DAG. A control that merely *renames* the shift still elides, and
correctly so — a field initialised from the same value as `cap` really is related
to the length. A control must withhold the relation, not rename the term.

**The width has to reach the seed as a literal.** `operand_affine` needs a
constant on one side of `malloc<i8>(cap + W)` for the `meta.length == cap + W`
relation to form at all, so whether `W` is folded into its uses decides whether
*any* `meta` access is bounded. `const_fold` therefore propagates a local when it
is a declared `const` **or** a `let` the body provably never writes — the same
guarantee reached by proof instead of by declaration, since the two spellings
mean the same thing. `hashmap.axle` had written `let`, which is why none of this
reached it: one sample went 154 `axle_panic_oob` → 94.

The write scan is the soundness-critical half. Substituting a literal for a
binding the body writes injects a value the running program may not hold, which
becomes a wrong length relation and then an elided guard on a genuine overrun —
so every unclassified shape counts as a write, and the `HirLValue` match is
exhaustive so a new place kind breaks the build. Pinned by
`relational_let_width_{covered,reassigned}`: the covered sample must bound
*identically* to the `const`-spelled one beside it, and the control — whose width
is written on a branch that never executes — must keep every check.

### Two soundness gates worth naming

- **A field's address escaping the class.** `&t.mask` is a legal same-module
  borrow, so `external_write::collect_external_stores` treats it as a write of
  that field — mirroring the internal `AddrOf ⇒ barrier`. Without it the
  invariant verifies and the masked read elides out of bounds. Pinned by
  `axle_sema/src/tests/relational_invariant.rs::test_addrof_of_a_class_field_drops_the_invariant`,
  which reddens if the gate is removed.
- **`Param(0)`-as-`self` in a static method.** `terms::is_self` reads `Param(0)`
  as the receiver, which a *static* method does not have. Verified to need no
  fix rather than assumed: a static method that breaks a candidate is caught by
  the verify pass itself (it sees the store and fails to verify — a
  `static wreck(t){ t.cap = 0 }` does not verify `mask <= cap`), and one that
  only *reads* an instance is sound because a verified class invariant holds for
  every instance. No elision path turns the miscount into an OOB, so per the
  doctrine — no gate without a reddening repro — none was added.

### Container internals — what the tier reaches, and its guards

A minimal `ArrayList` program compiles to **zero** `axle_panic_oob` and
`dijkstra_heap` to 7 (count `call` sites — a plain `grep -c` also counts the two
`declare` lines). Four defects had to close first, each invisible in the same
way: an access that is never *recorded* reads exactly like one that cannot be
proved.

1. *An index may be a field* — `base_term` took only a local or a parameter, so
   `self.data[self.len]`, every container's append, was never recorded.
2. *A relation may be stated across a cast* — every container guard is written
   `(index as i64) >= self.len`, and neither operand side peeled it, so the
   index↔length relation was never recorded either. Both sides share
   `decompose::peel_widening_int_cast`.
3. *An array alias binds two names to one buffer*, so their lengths are equal —
   a fact the value equality does not carry, since a length is a separate term.
4. *A field rebind retires that field's length term*, so it is **projected**
   (`eliminate_key`) rather than forgotten.

Guards: `relational_container_internal_covered` (a **run**-corpus sample
returning 188, so a wrong elision is a wrong exit code rather than a green IR
count), `axle_sema/src/tests/relational_class_invariant_stamp.rs`, and
`axle_sema/src/tests/relational_write_shape.rs`.

The accessor stamp (`HirFunction::accessor`) is covered by
`relational_write_shape.rs`: the three shapes on one class must each be stamped,
the real stdlib `ArrayList.set` must be recognised, and five tails must be
**refused** (a second store, an extra effect, a derived stored value, a
conditional store). It is never serialised (`serde(skip)`) — a generic stdlib
method is monomorphised per user compile, which renumbers the body its payloads
were cloned from. Its one hazard is freshness, and the schedule names it: the
pass sits immediately before `fault_lower`, so a pass rewriting a body in
between would leave the stamp stale.

- [`value-range.md`](value-range.md) — the per-value `range` interpreter and
  `div_guard` this pass runs after, plus `loop_bounds_hoist`, the
  preheader-precheck tier that runs later in the same schedule.
- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — the
  lowering-time `bounds::infer` (constant AND-mask, static `T[N]`) and the
  `BoundsCheckPolicy` field codegen reads.
- [`lowering-stamps.md`](lowering-stamps.md) — where this pass sits in the
  schedule.
- [`conditional-fault-elision.md`](conditional-fault-elision.md) — the **general**
  mechanism: any function that faults (null / throw / trap) only under a
  relational guard `P`; prove `¬P` at a call and the box / poll / bounds branch
  all die together. Container accessors are one instance, not the scope.
