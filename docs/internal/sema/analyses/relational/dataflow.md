# The CFG and forward must-dataflow

**What.** The relational solver: a CFG of one function body and a forward
must-dataflow over the difference-bound state.

**Why.** A guard elision needs a relation that holds on **every** path to the access.

**How to read it.** The CFG, what kills a relation, the transfer order, the closure
steps, the merge, then the two consumers (fault elision, width stamping).

| Question | Section |
|---|---|
| Why is the whole function skipped? | [what the CFG models](#what-the-cfg-models) |
| Why did my relation disappear? | [what invalidates a relation](#what-invalidates-a-relation), [container size](#what-a-call-does-to-a-containers-size) |
| In what order does a node apply its facts? | [the transfer](#the-transfer) |
| Why is `i % m` or `2*i+1` not bounded? | [the closure steps](#the-closure-steps) |
| Why does a fact die at a merge? | [merge strategies](#merge-strategies-meet_states_closing) |
| Why is a `recv.get(i)` still checked, or a cast not `nsw`? | [fault bridge](#fault-elision-bridge), [width stamping](#width-stamping) |

| In the code | File (under `bounds/relational/`) | Entry point |
|---|---|---|
| CFG build | `graph/cfg.rs`, `graph/cfg/{stmt,loops}.rs` | the per-statement walk |
| solve | `dataflow/flow.rs` | `solve_unit`, `run_dataflow`, `Transfer::apply` |
| read-back | `dataflow/read_solved.rs` | `solve` |

It runs inside the `relational` row of the analyses table.

## The two halves

The relational solver answers one question per array access: does a
difference relation hold at this point of the function? It works in two
halves:

1. **The CFG** (`graph/cfg.rs`) turns the structured HIR of one function into a
   block-granularity graph, where each node carries the relational facts its
   statements add or remove.
2. **The dataflow** (`dataflow/flow.rs`) propagates the difference-bound state
   over that graph to a fixpoint, using the kernel's forward engine.

The state at a node is a set of facts `hi − lo ≤ c` that hold on **every** path
into that node. Merges therefore intersect, and the solver is a *must*-analysis:
a fact survives a merge only when every incoming path proves it.

```text
        entry  {n ≥ 0}
          │
   ┌──────▼──────┐
   │ header      │◀────────────┐  merge = intersection
   │ assume i<n  │             │  (only facts on EVERY path)
   └──┬──────┬───┘             │
  true│      │false            │
   ┌──▼───┐  │            ┌────┴────┐
   │ body │  │            │ update  │  i = i + 1
   │ a[i] │  │            │  node   │
   └──┬───┘  │            └────▲────┘
      └──────┼─────────────────┘
             ▼
           exit
```

## What the CFG models

`cfg.rs` walks the structured HIR into the block-granularity graph.

**Modelled** — `if`, `while`, `for`, `for-of`, `do-while`, plus `break` and
`continue`.

**Bails the whole function** — every statement the walk does not model, such as
`try`, `synchronized`, `defer`, a super-call or a nested item (the test
`test_cfg_still_bails_on_an_unmodelled_construct` pins `defer`), and any shape the
kernel builder refuses to wire. The bail is total
rather than approximate, and the reason is the asymmetry of the merge:

> a dropped edge removes a merge, and for this must-analysis a missing merge is a
> *more precise* state — i.e. a false fact.

A bailed function is left with every check intact.

**Assume-nodes.** Each `if` / loop guard becomes a synthetic **assume-node**
carrying its polarised edges: the guard's true edges on the taken branch, its
false edges on the other.

**The `for` update** is emitted as its own node, and every path that completes an
iteration runs it: the fall-through and each `continue` alike, as codegen
branches a `for`'s `continue` to its update block. A `break` or `return` leaves
without it. A dropped update would let a continued iteration re-test the guard
at a value the update never produced.

An index access **inside** the update is elidable like any other, but its one
source node is reached by all of those visits: its guard is stamped `Elided` only
when **every** visit proved it in-bounds. A single proof is not a proof of the
paths that did not make it.

**A `for-of` over a range** (`0..n`) seeds the induction variable's bounds onto
its guard-true edges (`lo <= v < hi`, or `lo <= v <= hi` for an inclusive range),
unless:

- the body rebinds `v`; or
- a bound is a field or length rather than a bare `Local` / `Param` that the body
  leaves untouched.

Both refusals come from one fact: the range evaluates its bounds once, so a term
a call can move between iterations would turn `v < hi_at_entry` into
`v < hi_now`, a bound the loop never held.

**A loop's preheader bounds check** (`bounds_prechecks` on the `while`, `for`
and `for-of` loop statements, written by `loop_bounds_hoist` and by
`auto_vectorize` for its vector main loop) is judged as the access at the
range's last index. It runs once, before the first test, so it is recorded on a
node of its own at that point (`note_prechecks`, `record::build_precheck_rec`).

```text
for (iv = lo; iv < n_vec; …)        precheck: receiver a, end = hi (+ offset)
        │  read as
        ▼
a[hi − 1 + offset]                  upper half only
```

| The record is posed when | Why |
|---|---|
| step, stride and extent are `1`, with no index limit and the default window | the last index is then the end minus one, a term the store can name |
| the first value is a literal `>= 0` | the lower half is the vectoriser's premise, so only `idx < len` is asked (`Halves::UpperOnly`) |
| the length source is known | a guard with no length names nothing to relate to |

A discharged guard is removed from the loop (`drop_discharged_prechecks`), and a
guard that is not posed or not proven stays. Guarded by
`crates/2-sema/axle_sema/tests/pipeline/relational_restated_guard.rs`.

**Everything else** — a `for-of` over anything but a range, and `do-while` —
models only the loop shape. A `do-while` header is a *post*-test: the body is
entered from a `pre` node on the first iteration, and is re-entered through the
header on the latch.

## What invalidates a relation

| Trigger | What it drops |
|---|---|
| A write to the binding | `node_kills` — every relation naming that binding, and every term rooted at it |
| A store into field `f`, through **any** receiver | every relation over `f` rooted at a name whose object the store can reach (`self.f`, `p.f`, `p.f.length`), and those names' `ContainerSize` |
| A store through a pointer | every field term and every `ContainerSize` |
| `&x.f` | the terms of field `f`: a pointer the analysis does not follow may overwrite that field |
| `&x` | the relations naming the binding `x` |
| A **field barrier** | the relations the barrier could rebind |

**A store is told apart by the field it fills, never by the name it is spelled
through.** The receiver may be the guarded place itself, a local alias of it
(`let q = b; q.len = 0`), a field path that reaches the same object
(`h.bag.len = 0`) or a pointer (`*p = 0` after `p = &b.len`). Killing only the
spelled place leaves `i < b.size()` or `i < b.data.length` standing under the
other name, which is a stale value or an out-of-bounds read. `ContainerSize`
falls with the field store because a size accessor returns a field.

**What a store can reach is decided by class, never by name.** A store typed
against class `O` fills its slot in every object an `O` name may hold, so it
reaches a name of class `C` when `C` and `O` may be one object
(`HirProgram::may_be_one_object`): the same type, or two classes one of which
inherits from the other. A struct or an enum is a value no other type shares;
a trait-typed name may hold any declarer, so a trait always may. A store
into a struct element, such as `self.entries[k].value` in a map whose `cap`
sits at the same index, leaves the map's relations alone. `domain::field_classes`
holds each function's table of name classes; a name of unknown class reads as
reachable.

The vocabulary is `domain::terms::Overwrite`, produced by
`graph::extract::lvalue_overwrite` and read by `KeyMap::kill_keys`. Guarded by
`crates/6-tools/axle_cli/tests/integration/relational_alias_matrix.rs`, which
builds one program per spelling at `O0`, `O1` and `O3` and holds the three to
the same outcome.

A **field barrier** is a construct that could rebind a `self` scalar or a
buffer's length behind the analysis's back (`graph::field_barrier::contains_field_barrier`).
A call rebinds a field only by receiving the receiver, so the rule is narrowed
as follows:

| Construct | Barrier? |
|---|---|
| a call that receives `self`, as method receiver or direct argument | yes |
| a call that receives a **reference-typed** bare binding (a handle or a buffer) | yes, since it may alias a tracked place |
| a call that receives only a **scalar** binding or **field values** (`self.meta`) | no |
| a call to a callee that **may park** the task (`@wait(parks)`, an `await`, or a call to either, transitively), or whose target names no single body (trait slot, import, explicit constructor) | yes, whatever it was handed |
| a call to a callee summarised as writing nothing in its caller's memory (`CalleeWrites::Nothing`) that cannot park | no, whatever it was handed |
| an indirect (closure) call | yes, conservatively |
| a closure capture, or an escaping `&x` | yes |
| a launch or suspension | yes |

The launch and suspension kinds — `Spawn`, `JoinCreate`, `Await`, `AwaitTimeout`,
`CoroCreate` — are barriers alike: handing control to another
task that can rebind a field the guard still names invalidates the relation just
as a `self`-receiving call does.

A call to a parking callee is the same hand-off spelled as a call:
`self.channel.receive()` is handed a field place, which no argument test flags,
yet the parked frame lets another task rebind `self.data` and `self.len` through a
`Shared` handle. The question is answered by the suspension fixpoint
`axle_sema_facts` derives (`call::suspending`), lifted once per program
into `graph::parking_callees::ParkingCallees` and read through
`WriteFacts::may_park`, ahead of the no-write proof. It errs toward parking: a
function whose frame reaches a call the program cannot name is in the set, and so
is every function when the suspension graph cannot be built. Only the elision
path carries the fact; the invariant-verification and grow-helper scans, which
pass no `WriteFacts`, do not ask it. A constructor reached through `new T()`
(not a `Call` node) is not read for parking.

The "no write" exception is what lets a read-only probe loop (such as `get` or
`containsKey`) keep its `probed < cap` guard across calls that only read.

## What a call does to a container's size

Every call forgets every `ContainerSize`, then re-asserts what the callee's
**size effect** proves for each container it was handed: an append of `k`
shifts the size, a non-shrinking call keeps the `x ≤ size` edges, `Unknown`
keeps nothing. The effect is derived from the callee's body
(`interproc/size_effect/derive.rs`), and errs towards `Unknown`:

| In the callee | Effect on the tracked container |
|---|---|
| `self.len = self.len + k`, `self.len += k` (`k ≥ 0`), `self.len++` | an append of `k` (or 1) |
| any other store into the size through the tracked binding (`= 0`, `-= k`, `--`) | `Unknown` |
| a store into the size's field through **another** name (a second parameter, a local alias, a field path) | `Unknown`: it may be the same object |
| a store through a pointer, `&self.len`, a rebind of the binding | `Unknown` |
| a call handed the binding | that callee's own effect on the position |
| a call **not** handed the binding | non-shrinking only if its write summary (`writes_when_called`, or `call::writes::at_call_without_a_body` for a builtin) stores into no field that can reach the size |

The last row is what an alias costs: a callee not handed the container may
still hold it through another argument or a capture. A store reaches the size
when it fills the size's index in a class that may be the container's (the
same rule as the kill above), so a store into an unrelated class does not count
against it.


## The transfer

`run_dataflow` (`dataflow/flow.rs`) runs the forward must-dataflow to a fixpoint.
The kernel's `forward_dataflow_widened`, fed one `WidenedSolve` struct, owns the walk, the branch meet and the round iteration. `flow.rs` owns the per-node **transfer**, which is the analysis
policy. The sibling `dataflow/mod.rs` only declares the modules:

| Module | Owns |
|---|---|
| `flow.rs` | the transfer, the meet at merges, and the loop-header widening |
| `units.rs` | which bodies are analysed, and what each may assume at entry (cost decisions) |
| `harvest.rs` | what is read off a solve, and so which bodies are solved at all (a cost decision; table below) |
| `nonneg.rs` | the non-negativity fixpoint (the lower bound the upper bound needs) |
| `guarded_steps.rs` | the counted-loop increments the loop's own header keeps from wrapping, which let `nonneg.rs` keep a counter non-negative across `i += 1` |
| `call_site_verdicts.rs` | what the solves proved at each call node, folded over every visit: a node keeps a verdict only when every path through it proved it |
| `merge.rs` | the pinned merge and the in-state read, shared by the solve and its reader |
| `read_solved.rs` | the single reader of a converged state |
| `bridged_access.rs` | the slot access a `recv.get(i)` shaped call stands for |
| `interface_facts.rs` | what a call proves about its actuals, over the callee's canonical keys |
| `width_stamp.rs` | the width witness, projected onto the narrowing casts it justifies |

A body is solved only when something is read off it. The question is
`Harvest`, asked by the unit filter before the solve and by the reader after it:

| Units | World | Read off the solve |
|---|---|---|
| container internals | either | the bounds checks |
| the program's bodies | open: an indirect or trait-dispatched call, or no `main` | the bounds checks, the fault of a slot call (`recv.get(i)`) |
| the program's bodies | first-order | those, and what every call proves about its actuals |

The last row is what a callee's entry facts are met from. An open world never
lists every caller of a function, so `entry_facts` concludes nothing there and a
body that only passes values on has nothing to prove.

The merge is the kernel's branch meet (`Dbc::join`), applied per predecessor by
`meet_at` and, at real merges, wrapped by `meet_states_closing` (see below).
Loop headers widen: the first rounds of a loop are a plain join, and a bound that is
still loosening after that widens to `⊤`. The code after a loop is read once the loop
has settled. Widening only loosens, so the must-analysis
stays sound.

The result is trusted **only on convergence**. A solve that does not converge
returns no state, and nothing is elided.

The per-node transfer is `Transfer::apply`. `StandingFacts` holds the floors and
the windows of step 6, derived once per solve. The order the code applies:

1. **Snapshot** the grow, shift and container-size edges from the *pre-kill*
   state, to re-assert after the kill.
2. **Eliminate** each rebound key (`payloads[node].projects`) before its kill, so
   a bound held only transitively through the old value survives as a direct
   edge.
3. **Kill** every relation naming a written binding (`forget_keys`).
4. If the node is a **field barrier**, **reinject** the relations the barrier
   could not have changed.
5. Add the **assume** edges. A guard that contradicts the state describes no
   execution, so the node becomes unreached.
6. Inject the **container-size floor** and the **length floor** (`cs ≥ 0`,
   `len ≥ 0`), then every term's **machine window** (`lo ≤ t ≤ hi`, see
   [Machine windows](#machine-windows)).
7. **The field closure** (`field_closure`, a `KeyClosure`): close the field subgraph over κ0 to direct edges.
8. Inject **nonneg** locals as κ0 edges.
9. **`close_masks`**, then **`close_quotients`**, **`close_products`**,
   **`close_selections`** and **`close_clamps`**, each gated on the state.
10. Re-assert the snapshot edges from step 1.
11. Instantiate the **callee summary** at this call's exits.

Steps 3, 4, 5 and 7 are the load-bearing ones: a missing kill is a false fact, a
missing reinjection is a lost fact, and a missing close is a relation that the
sparse merge cannot see.

## Machine windows

Every value of an integer type lies in that type's range, so every term has a
constant ceiling and floor whatever the program does. The difference domain
cannot derive them from the relations, and two transfers need them:

- **The self-step shift.** `x = x + c` keeps `x`'s floor only when the sum
  cannot wrap, and `crates/2-sema/axle_sema_kernel/src/relational/step.rs` proves that from a ceiling of `x`
  against κ0. `len < cap ≤ data.length` gives one only once `data.length` is
  bounded.
- **The product gate.** An index bounded by a container's size escapes overflow
  only through a constant ceiling (see [the product gate](#the-closure-steps)).

The kernel engine `axle_sema_kernel::relational::TypeWindows` (`crates/2-sema/axle_sema_kernel/src/relational/windows.rs`) holds them, and the flow re-injects them at step 6. Sema supplies only the policy of which term has which window:

| Term | Window | Source |
|---|---|---|
| a binding, a field | the integer type of an expression that reads or writes it | the window scan |
| `Len`, `FieldLen`, `PlaceFieldLen` | `limits::ARRAY_HEADER_KIND` | an expression of array type whose length it is, in the window scan |
| `ContainerSize` | the accessor's return width, or `STDLIB_CONTAINER_SIZE_MAX` | `size_ceiling`, at the call |

The window scan is `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/graph/cfg/window_scan.rs`,
a full walk of the body rather than the spine: a term read only behind a
barrier is typed all the same. A length takes its window from an array-typed
expression, never from its shape, because a `FieldLen` key can name a scalar
field. Two notes for one term meet, since each is true.

The windows hold at every node, so a relation they already imply is no class
invariant: the inference drops it (`TypeWindows::implies`), which keeps the
candidate set to what a body actually proves.

This is what elides the append store `self.data[self.len] = v`. Its lower half is
`len ≥ 0`, which the invariant tier re-proves across `self.len = self.len + 1`
only once the window of `data.length` lets the shift keep the floor. Guarded by
the IR test `relational_append_store_elides_once_the_length_fits_its_header`.

### A counted step that cannot wrap

A step `i += 1` keeps a counter non-negative only when the header that guards it
proves `i` below the type's maximum. A `while (i < n)` whose body writes `i` only
at the step, with `n` compared in `i`'s own width, qualifies: the step runs only
after the header, so `i` is at most the maximum minus one.

Any other write, or a bound in another width, leaves the step unproven and the
counter's non-negativity unproven with it. `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/dataflow/guarded_steps.rs`
(`GuardedSteps`) records the steps proven this way and `nonneg.rs` reads them.

The proof is about the counter's own step, not about monotonicity. A counter that
only increases may still wrap, so it is no licence to elide a signed division
guard on a divisor.

## The closure steps

Five recognisers turn a value-producing shape into an edge. The premises are not
optional — each one is what keeps the edge from being a claim about a value the
seam may not hold.

| Step | Recognised shape | Edge it proves | Premise |
|---|---|---|---|
| `close_masks` | `slot = X & self.mask` | `0 <= slot <= mask` | `mask >= 0` |
| `close_selections` | `target = a < b ? a : b`, `target = a.min(b)` | `target >= 0` | **both** operands non-negative |
| `close_clamps` | `max(min(v, X), B)`, `min(max(v, X), B)` | `target <= X`, or `target >= X` | `B <= X`, or `X <= B` |
| `close_quotients` | `(base + off) / k`, `(base + off) >> s` | `0 <= target <= base + off` | a non-negative dividend |
| `close_products` | `target = base * k + c`, `k >= 1`, `c >= 0` | `target >= base + c >= 0` | `base >= 0`, **and** a constant ceiling on `base` |

`close_masks`, `close_selections`, `close_clamps`, `close_quotients` and
`close_products` live in `invariant/consume.rs`, and each only wires one record
kind to a kernel engine: `bound_mask`, `floor_extremum`, `bound_clamp`,
`bound_quotient` and `scale_bound` (`axle_sema_kernel::relational`). The engine
checks the premise and stores the edges, or refuses and stores nothing; its
verdict is traced under `AXLE_REL_TRACE`. The capacity grow is the same kind of
transfer, `grown_edges`, wired by `container::grow`. The upper half of a minimum
comes from the CFG builder's own recognition (see `close_selections` below).

### The field closure

The sparse merge is *syntactic*: a field↔field relation held directly on one path
and only transitively (through a constructor argument) on another has two
different `DiffKey` spellings, and the intersection drops both. Closing the field
subgraph (+ κ0) to direct edges after each transfer makes the merge *semantic*
for fields.

The closure is the kernel primitive `close_over`:

1. it lays the store out as a `Graph`;
2. `Graph::bounds_among` collects every transitive difference among the keys;
3. each one is tightened into the store.

That is `tighten_into` of a `summarize` over the keys, without building the
summary.

**One closure per solve.** The transfer runs it at every node, through a
`KeyClosure` built once for the solve. Most nodes hand on the state they
received, and the closure depends on the store alone:

| The store | What `KeyClosure::close` does |
|---|---|
| any, when the solve has no field key | returns at once |
| equals the last store the closure narrowed nothing in | returns at once, one comparison |
| names fewer than two of the keys | leaves it as found, without laying it out, and remembers it |
| any other | closes it, and remembers it if nothing narrowed |

A relation needs two of the keys, so a store that names one of them or none has
nothing to close.

The kills, the `x := x + c` shift, and the seed/assume tightening are the kernel
`forget_keys` / `shifted_edges` / `tighten`. `flow.rs` holds only the order in
which they run.

### `close_masks`

A masked index `slot = X & self.mask` becomes `0 <= slot <= mask`, **only when the
current state proves `mask >= 0`** (`query_diff(0, mask) <= 0`). The reason is
that a bitwise AND only clears bits, so `X & M` lies in `[0, M]` whenever `M ≥ 0`,
whatever `X` is. With a negative mask the result could be any value.

Nonneg locals are injected as κ0 edges at *every* node, which is a
whole-function property. That makes it robust to a counter's own increment kill,
so a capacity guard `probed < cap` composes with `probed >= 0` to prove
`cap >= 1`.

### `close_selections`

A minimum `target = a < b ? a : b` becomes `target >= 0` **only when the current
state proves both operands non-negative**. One is not enough: the minimum is the
*other* operand whenever that one is smaller, so a single floor would be a claim
about a value the selection may never take.

Its matching *upper* edges (`target <= a` and `target <= b`, both true at once)
are unconditional. They come from the CFG builder's own recognition,
`decompose::selection_operands`, beside the mask, quotient and product
recognisers. The ordinary join of the two arms could say only
`target <= max(a, b)`, a bound no difference edge names.

What makes it a minimum rather than an arbitrary selection is that the comparison
and the arms close on the same pair in the operator's orientation. Swap the arms
and it is a maximum, which needs no conditional step: `target >= a` is already one
of its own edges.

The same recognition covers the call spelling. A signed `a.min(b)` / `a.max(b)`
reaches the graph as an ordinary call of a stdlib function, so sema stamps which
extremum it is on the call (`CallEffect::int_extremum`) where the method is
resolved, and `decompose::ExtremumCall` reads that stamp — never the callee's
name. Each operand the domain can name bounds the result on its own, so
`(x + k).min(w - 1)` keeps `result <= w - 1` although `x + k` is not an affine
term. An operand that could write a binding is refused, and an operand naming the
target itself is its *old* value and is skipped. The seeding lives in
`graph/cfg/extremum.rs`, for the ternary spelling and the call spelling alike.

### `close_clamps`

A clamp nests the two extrema: `max(min(v, X), B)` or `min(max(v, X), B)`. The
outer call gives its own half unconditionally (`result >= B` for the first).
The other half is `X` only where `X` and `B` are ordered: `max(min(v, X), B)` is
`X` when `B <= X` and `B` otherwise, so `result <= X` is added **only when the
state proves `B <= X`**. The mirror adds `result >= X` once `X <= B`.

That premise is what keeps `max(min(e, w - 1), 0)` honest at `w = 0`, where the
result is `0` and no `px[a]` with `a <= w - 1` holds. Inside `for (x of 0..w)`
the state has `w >= 1` and the ceiling is added; with `w <= px.length` it
composes to `a < px.length`.

### `close_quotients`

A halving `target = (base + off) / k`, or the same value written
`(base + off) >> s`, is bounded into `[0, base + off]`, **only where the state
proves the dividend non-negative**. For a non-negative dividend the two spellings
compute the same value, which is why both are accepted. The dividend must be
non-negative for the bound to hold: a truncating division of a negative value
rounds towards zero.

### `close_products`

A *scaled* index `target = base * k + c` (`k >= 1`, `c >= 0`, either the `*` or
the `<<` spelling) becomes `target >= base + c >= 0`. It is the upward mirror of
`close_quotients`. The graph algebra is the kernel's `scale_bound`, and
`consume.rs` says only which assignments were recognised.

Both premises are discharged against the state, and **neither is optional**:

- `base >= 0`: a negative base reverses the scaling;
- a **constant** ceiling on `base` low enough that `base * k + c` cannot wrap.

Multiplication wraps to a *negative*, the opposite of what the transfer asserts,
and nothing downstream catches it. A wrapped index satisfies any `idx < len` it is
later paired with, precisely because it is hugely negative. The ceiling premise is
therefore a **soundness** gate, not a precision one. It is queried with a deeper
budget, `REL_PRODUCT_CEILING_HOPS` (`12`), because that chain runs all the way
out to κ0 rather than stopping at a length term.

The constant it reaches for is the **container-size ceiling**, the smaller of two
bounds:

- **The accessor's width.** A class whose recognised `.size()` accessor returns an
  `N`-bit integer cannot report a size above `2^(N-1) - 1`. At `i64`, the width the
  stdlib collections answer, that is `i64::MAX`, and the product gate stays shut
  on it alone.
- **The memory it counts**, for a stdlib collection only:
  `limits::STDLIB_CONTAINER_SIZE_MAX` (`2^62`). A stdlib collection keeps its
  elements in memory, so its count is bounded by the address space of every
  supported target, and `2*i+1` over an index below `2^62` cannot wrap. The
  class must be declared by the stdlib, keep elements in an array field and
  answer through `size` (`LengthTable::is_memory_backed`). A user class, or a
  stdlib class with an integer getter and no elements, has no such bound, so it
  keeps the width alone.

An index proven `< recv.size()` is thereby below that ceiling. The ceiling is
injected per node beside the container-size floor, as the same kind of type-level
fact.

The motivating shape is the sift-**child** `l = 2 * i + 1`, whose premise
`i >= 0` comes back round the loop *from the child itself*. The transfer alone
settles nothing. The cycle is closed by proposing `κ0 − i <= 0` as a loop
invariant (`Round::propose` in `whole_program/propose.rs`, which seeds the candidates
from the bases of recognised quotients). Everywhere else the lower bound already has two sources,
and a candidate that re-proves a known fact still costs a full fixpoint round.

## Merge strategies: `meet_states_closing`

A loop that maintains `idx < len` (or `size <= recv.size()`) only *transitively*
loses the bound at the sparse per-edge join. The bound routes through κ0, a
counter chain, or the `ContainerSize` bridge rather than a stored `idx − len`
edge. Two mechanisms pin it:

- a universal **container-size floor** `κ0 − ContainerSize <= 0`, injected per
  node, which is sound because a size is never negative;
- a **targeted pre-meet materialisation**, `meet_states_closing`, which at every
  real merge (a loop header or an if-join) queries each `idx − bound` pair and
  tightens only the proven (`q <= 0`) edges into each incoming state *before* the
  join.

The `bound` ranges over every length flavour (`KeyMap::bound_keys`: `Len`,
`FieldLen`, `ContainerSize` and so on), not just container sizes. The `idx` side
(`Cfg::index_keys`) is the set of counter-carried bindings, meaning those guarded
against a bound plus every quotient, product, shift or rebind target that feeds
one. A plain-array counter therefore recovers exactly as a container size does.

The **lower** half `κ0 − idx` is pinned by the same mechanism and for the same
reason. On the path where `smallest = l` the fact is stored against `l` and
reachable only through the equality. On the path where `smallest = r` it is
stored directly. The two are two spellings with no common key, so the join drops
both.

The cost is confined to merge nodes: about `O((idx + bound) · hops)` per merge.
Doing the same close-over at every node is what costs compile time.

**The reader meets the same way.** A statement that follows a branch is itself
the merge node: the CFG wires the next statement to the union of the branch
exits, with no separate join node. An access in that statement
(`h.get(smallest)` right after `if (…) { smallest = r; }`) reads the node's
in-state, so that read must be the pinned meet the solve computed, not a plain
intersection. With a plain one the access loses the relation the solve had just
materialised, while an access one statement later, reading the node's out-state,
still has it — the two accesses disagreed on one fact. `dataflow/merge.rs` holds
the one door (`in_state`, with the `MergePins` the solve also builds);
`read_solved` reads through it. The pinned meet only materialises bounds each
predecessor already entails, so reading through it proves nothing the solve did
not. Samples: `relational_join_covered`, with `relational_join_upper_uncovered`
(a branch value that can reach the bound) and `relational_join_lower_uncovered`
(one that can go negative) keeping their checks.

### The per-statement CFG-granularity wall

The counter in the dijkstra sift loop advances by a *rebind*, `i = parent` (with
`parent = (i - 1) / 2`), not by a linear `i = i - 1`. The linear form is carried
by the `shifts` transfer already. Each statement is its own CFG node, so the
rebind's `forget(i)` severs the transitive `parent → i → len` chain, and the
sparse merge cannot recover it.

The kernel `eliminate_key` projection fixes this. The CFG marks each rebound key
in `Payload::projects` (set in `graph/cfg.rs`), and the transfer applies the
elimination before the kill. The elimination composes `parent ≤ len` into a
direct edge first, and the merge closure then keeps `i − len` across the loop
header. Both halves are necessary. Either alone leaves the access checked. Two
samples lock this: `relational_sift_rebind_covered` (elided) and
`relational_sift_rebind_uncovered` (kept checked), together with their IR guard
test.

## Fault-elision bridge

The recovered proof is consumed by the conditional-fault elision
([conditional-fault-elision.md](../conditional-fault-elision.md)), whose syntactic
guard-walk cannot see a bound established only in the dataflow.

Per `recv.get(i)` / `recv.set(i, v)` call node, `relational::run` harvests the
nodes where the converged state proves `0 <= i < ContainerSize(recv)`. It writes
them into `HirProgram::discharged_faults`, a side-table keyed by node id, rebuilt
each compile and not serialised. The field is named for the general mechanism,
not for container accessors: any callee that faults only under a relational guard
qualifies.

**A node is discharged only when every visit proves it.** A call in a `for`
update is reached on the latch and on every `continue`, each with its own state,
and the retargeted call serves all of them. `dataflow::call_site_verdicts`
files each reached visit and publishes a node only if no visit kept the fault;
the width witness follows the same rule, and the interface facts of a node are
the meet of its visits' stores (`relational::intersect`), so the callee assumes
only what every caller path proves. Nothing is filed under the shared synthetic
node id. Guarded by `test_call_site_verdicts_*`.

`guard::discharged` treats a node in the set as a complete upper and lower proof,
and retargets the call to the raw access. Sema stamps the fact and the consumer
reads it (CONV-001). It never re-derives the dataflow.

## Width stamping

A narrowing cast `X as TP` can be emitted as a plain truncation or as
`trunc nsw`. The `nsw` form records that the truncated value fits, and the
`sext (trunc x)` round trip a narrow API forces on its callers is then the
identity on `X`. The relational solve justifies the witness when it proves the
operand's range.

The chain is:

1. `size_ctx::call_record` admits an index actual `X as TP` only after gating
   `TP >= the receiver's size width`.
2. The solve proves `0 <= X < ContainerSize(recv)` for the call.
3. `size_ceiling` bounds the size by the accessor's declared return width: a
   size returned as `i32` satisfies `ContainerSize(recv) <= 2^(w-1) - 1`. A
   stdlib container is further capped at `limits::STDLIB_CONTAINER_SIZE_MAX`.
4. Together these give `0 <= X <= 2^(TP-1) - 1`, so the truncation keeps the
   operand's value.
5. `relational::dataflow::width_stamp` stamps the cast's `narrowing_fit` witness
   (`HirCastExpr::narrowing_fit`) to `NarrowingFit::SignedValue`. Codegen's
   `expr::casts` reads it and emits `trunc nsw`.
6. `narrowing_roundtrip` (a row after `accessor_coalesce`) rewrites the pair
   itself: a sign extension of a truncation stamped `SignedValue`, over an operand
   of its own type, becomes the operand. `HirExpr::take_proven_round_trip` reads
   the stamp and nothing else.

### Why the pair is dropped in the HIR

LLVM does not use the flag to fold the pair. Its canonicalisation rewrites
`sext (trunc nsw x)` into `ashr exact (shl x, 32), 32` and forgets the flag, so
the round trip survives every optimisation level, as a `shl` + `ashr` on each
address built through it (checked on LLVM 21.1.8 with `opt -passes=instcombine`
and `-O3`). The fold therefore has to be written where the fact was proven, and
it runs after `fault_lower` and `accessor_coalesce`, whose recognisers read the
pair. A truncation with nothing under it that widens back keeps its `trunc nsw`;
it is the witness, harmless, and the only form a call argument can take.

The premise is **not** "a length fits in `i32`". It is that `size_ctx` equates
`recv.size()` with the term `ContainerSize(recv)`. Every `Elided` this engine
stamps already rests on that equation. If it fails, the program is already
performing an unguarded out-of-bounds access, and the marginal harm of `nsw` is
turning a wrong value into poison in a program that is already writing out of
bounds.

### Why the witness carries its provenance

`narrowing_fit` is written by two passes, from premises that cannot see each
other. The field is wrapped in `Stamped<T>` (`axle_hir_core/src/stamp/mod.rs`), which
records the writer:

- `range` proves a *value* premise and rewrites its verdict every round, negative
  answers included;
- a *width* premise holds for values the interval domain sends to `⊤` because
  they came out of memory.

The two passes write through two doors on `HirCastExpr`, which hold the
who-wins rule in one place: `settle_value_fit` (range) rebuilds its own verdict
and declines when the relational pass owns the stamp, and `refine_width_fit`
(relational) only ever raises the fit. The private `set_narrowing_fit` beneath
them is the only assignment of the field. The exclusion protects a truncation that drops bits on purpose, such as a hash
folded to an index: a rise there would be a miscompile, not a gain.

This is why a truncation outside the index slot of a discharged
bounded-accessor call is never in the set.

## See also

- [domain.md](domain.md) — the difference-bound kernel
- [invariants.md](invariants.md) — the class-invariant tier
- [interprocedural.md](interprocedural.md) — whole-program fixpoint
- [../relational.md](../relational.md) — routing index

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Function with an unmodelled statement (`try`, `synchronized`, `defer`, super-call, nested item) | Bails the whole function; every guard stays `Checked` | Modelling the statement as a CFG shape in `graph/cfg/stmt.rs` |
| `for-of` whose bound is a field or length | No induction seed on the guard-true edges: the bound may move between iterations | Would need a term the body cannot move; not wired |
| Call that hands a reference to a callee not summarised as writing nothing | Treated as a field barrier; the relations it could rebind are dropped. A callee that stores scalars is one: it may store the field the relation reads | `graph/field_barrier.rs`, fed by `HirFunction::writes_when_called` ([callee writes](../effects/callee-writes.md)) |
| Indirect (closure) call | Always a field barrier, however its arguments read | Not planned: the target is unknown |
| Call to a callee that may park, or to a trait slot / import | Field barrier whatever it was handed; a trait slot is not expanded over its declarer rows, so a non-parking dispatch loses the relation too | `graph/parking_callees.rs`, `WriteFacts::may_park`; expanding slots would read `TraitRows` |
