# The range analysis — forward abstract interpreter

The **`range`** analysis (`hir_analyses/bounds/range/`) is a forward abstract interpreter
over the kernel integer-interval lattice that elides the **array bounds check**
on every index proven within `[0, N)` of the constant length stamped on the access.

---

## What `range` stamps

The only durable output is the per-node bounds policy:

| Stamps onto | Field | Written value |
|---|---|---|
| `HirIndexExpr` (a read `arr[i]`) | `check: BoundsCheckPolicy` | `Elided` (never `Checked`) |
| `HirLValue::Index` (a write `arr[i] = …`) | `check: BoundsCheckPolicy` | `Elided` (never `Checked`) |

Codegen's index lowering (`crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs`)
reads `check`: a `Checked` index emits the `icmp uge idx, N → axle_panic_oob`
trap before the GEP; an `Elided` index emits the bare `inbounds` GEP with
no trap. The pass **only ever writes `Elided`** — it can tighten a guard
away but never re-introduce one, so an index already proven at lowering
(or by the auto-vectoriser, whose vector `Load`/`Store` builtins are
`Elided` by contract) is untouched.

`Elided` is *default-safe by omission*: the field is `Checked` unless
this pass proves otherwise, so an un-run `range` pass (or one that fails
to converge) simply keeps every trap.

### One reader, several sources — `nonneg_facts`

Four analyses answer "is this value `>= 0`?", each from a different premise:
`index_signedness` from a literal seed no write disturbs, this pass from a
converged interval, `relational` from a definition fixpoint over the shared
operator table, and the bare **integer literal**. Left to their own arithmetics
they do not agree on the edges, and a consumer that picks one gets a different
answer from a consumer that picks another.

`hir_analyses/shared/nonneg_facts.rs` makes that structural: every source **deposits**
what it proved under its own `SourceTag`, and every consumer asks the shared
reader instead of re-deciding. The verdict becomes a lookup,
so two sources cannot drift on the edges — and adding a fifth prover cannot
change an existing consumer's answer by accident.

The literal is deposited too, through `nonneg_facts::literal_proves_nonneg`,
even though `n >= 0` looks like a question no one could get wrong. What a call
site asking it inline gets wrong is not the comparison but its *surroundings*:
whether a widening cast is peeled first. Routing the question to the reader
leaves the peel where it belongs — a premise the caller owns and states — and
leaves exactly one answer to the question itself.

### Second output: `nonneg_values` → `assume` + unsigned div/rem

The same converged interval also feeds a program-level side table,
`HirProgram::nonneg_values: HashMap<HirNodeId, Interval>` (rebuilt each compile,
not serialised). Unlike a plain
sign flag, the map carries the **full proven interval** — a masked index
(`i & 1023`) or a `for`-of induction variable proves a tight finite `hi`,
not just `lo >= 0`. On the stamping pass, `eval` inserts a node-id at
the two positions codegen reads:

| Recorded at | When | Codegen reads it in | Effect |
|---|---|---|---|
| a `Call` **argument** | its interval is `>= 0` and its type is integer; the interval is stamped clamped to the argument type's window (`ProvenRange::clamped_to`), so `[0, 300]` for a `u8` is `[0, 255]` and the kernel never meets a bound its width cannot hold | `expr/args.rs` | emits `assume(arg >= lo)`, plus `assume(arg <= hi)` when `hi` is finite (not `POS_INF`), compared in the argument type's own signedness and width through `FnBuilder::assume_int_in_range` — a `u8` proven `[0, 255]` states nothing, since that is the type |
| a `Div`/`Mod` **operand** | *both* operands' intervals are `>= 0` | `ops/arith.rs` | picks `udiv`/`urem` over `sdiv`/`srem`. The recorded **bounds** are read too, one pass later: `positive_range` consults the divisor entry's interval and drops the signed div/mod UB guard when it proves `>= 1` |

The `assume` is the load-bearing one for a dynamic accessor. Once LLVM
inlines a body like `ArrayList.get` (which returns `T | null` and guards
`if (index < 0 || index >= len)`), the `assume(index >= lo)` dominating
the call lets it fold the `index < 0` half, and — when the recorded `hi`
is tight enough — the second `assume(index <= hi)` can additionally
discharge the `index >= len` half; either way the guard, the `T | null`
box, and the coalescing `select` of a `get(i) ?? d` collapse to a bare
load. This is the one fact LLVM cannot recover on its own: it does not
widen a loop-carried LCG, so the non-negativity of `seed = (seed*k) % M`
(and hence of `seed % size` used as an index) has to be handed to it. The
unsigned div/rem is the value-equivalent shorter form when both operands
are proven `>= 0` (`seed % 100000` converts; `seed % size64` does not, its
divisor being an unproven runtime `size`).

Both are *default-safe by omission* like the `Elided` stamp: an empty
`nonneg_values` (un-run or non-converged pass) emits no `assume` and keeps
the signed form — correct, just unoptimised. The map only ever stores
what was actually proven — a missed proof, or a proof that only reaches
the sign, means no entry or an entry with `hi == POS_INF`; codegen never
widens a recorded bound past what sema handed it.

#### Filter: `assume_utility` — only where a guard reads it

Proving the interval answers half the question. The other half is whether
the callee can *do* anything with it, and `range` does not ask: it records
every non-negative integer argument, so `add(list, value)`'s stored
element gets the same two `assume`s as `get(index)` twenty lines down. For
a parameter the callee never compares, indexes or divides with, that is
four instructions per call — two `icmp`s and two `llvm.assume`s — with no
consumer, and at `-O1` (the canonicalisation, which has no `assume`-consumer)
they reach ISel.

`hir_analyses::assume_utility` runs after `nonneg_params` (the last writer
of `nonneg_values`) and narrows each inert argument's own range: its
`CallSiteFacts::arg_ranges` entry goes `Proven` → `ProvenButInert`.
Codegen's `announce_arg_range` (`crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs`) announces only `Proven` and reads nothing
else. A reader holding only the node tells "nothing was proved here" from "a
bound was proved and deliberately not announced" — the reason the inert state is
a variant of `axle_hir::ProvenRange` rather than a second table filtering the
first (there is none: the verdict has one representation, positional on the call,
so no `HirNodeId` key can collide).

The pass is split by question: `verdict` settles what one body does with its own
parameters (copies into locals are followed by `ParamAliases`), `tested` records
which caller parameter reaches which callee position and saturates those edges
with the kernel's `propagate`, and `filter` reads the resulting `ParamUses` table
at each call and narrows the inert ranges. `mod.rs` holds the pass entry.

**A local is a copy of a parameter only while nothing writes it.** `let m = n;
if (m < 5)` consumes `n`; `let mut n = start; while (n > 1) { n = n / 2; }` does
not consume `start`, because `n` is reassigned and holds other values by the time
it is compared or divided. A local that is assigned, updated in place or has its
address taken anywhere in the body is no alias at all (the relation is
flow-insensitive), which errs towards withholding for a copy that is read before
its first write.

**The verdict is three-valued** (`verdict::ParamUse`): `Consumes` (compared
against a constant, indexed or divided with, sizing a loop or an allocation —
directly or through a callee), `Inert` (only stored, returned or computed over
with wrapping arithmetic, and every call it reaches is resolved and inert), and
`Unknown` (a callee with no statically known body, a forwarding edge that could
not be recorded, a body with nothing to read). An assume is withheld for `Inert`
alone; `Unknown` keeps it. `Consumes` outranks `Unknown`, which outranks `Inert`,
so a parameter forwarded to a consumer and to an unreadable callee is consumed.

**The fact is about the callee's parameter, not the argument's shape.**
Two existing recognisers look like they answer this and must not be used
for it: `relational::fault::fault_summary` only summarises a function whose
*leading* statement is `if (P) { return null }` / `if (P) { throw … }`,
and `HirAccessor::BoundedRead` additionally demands the exact
`i < 0 || i >= self.<field>` shape. The sample that pins these `assume`s
as load-bearing — `optimize/nonneg_interval_upper_bound.axle` — calls a
function returning `i32` that faults with `return -1`, tests against a
literal, and indexes nothing. Neither recogniser sees it, so keying on
either would delete a fact that demonstrably folds a guard. The criterion
is the weaker one: the parameter appears in a comparison, an index, or a
divisor position — directly, or forwarded to a call position that does
(a fixpoint, because the property composes through a wrapper). The
forwarding half runs as a least fixpoint over `(function, parameter)` nodes —
`axle_hir_facts::call::param_index::ParamIndex`, the same flattening
`ownership::param::store_away` addresses its interprocedural saturation by, driven by the
kernel's `dataflow::propagate` — so each node settles once rather than the
whole program being re-walked per round.

**Which way conservative runs.** The stamp is *negative*: only a proven-inert
argument loses its announcement, and that is deliberate. A withheld fact costs a
real bounds elision and shows up as a slower binary, never as a failure, and
nothing downstream reports it. So an un-run pass reproduces the
emit-everything behaviour exactly.

Every unresolved callee keeps its `assume`: indirect, trait-dispatched,
builtin, constructor, or native with no body to read.

The **constructor** is a target `HirProgram::resolve_call_fid` declines, and
rightly so. `direct_uses` indexes a ctor's parameters against its own body,
while an allocation node's arguments are shifted by the implicit receiver. A
ctor row would compare argument `i` against parameter `i` and withhold a bound
on a misaligned row.

**A native callee keeps its assume for a reason beyond "no body".** The assume
sits before the call and dominates the *caller's* code after it, where loop-trip
reasoning and later guards on the same SSA value read it. "The callee never reads
the parameter" shows nothing about those readers, so no list of natives (and no
`is_native` shortcut) belongs here.

Guarded by `optimize/assume_only_where_a_guard_reads_it.axle`,
`optimize/assume_kept_through_a_forwarding_wrapper.axle` and
`optimize/assume_withheld_for_a_copy_that_is_reassigned.axle` plus
`crates/6-tools/axle_cli/tests/integration/assume_utility_ir.rs`, which pin both
directions — two calls differing only in what the callee does with the parameter,
the real `StringBuilder.appendI32` wrapper that forwards to a comparing callee,
and a callee whose parameter only seeds a reassigned local — and by the unit tests in
`crates/2-sema/axle_sema/src/hir_analyses/arithmetic/assume_utility/tests.rs` for
each `Unknown` path.

### Third output: `loop_guard_ranges` → `short_trip`

For every `while` whose guard is a pure integer comparison, the interpreter also
files the intervals of the guard's two operands in
`HirProgram::loop_guard_ranges: HashMap<HirNodeId, HirLoopGuardRanges>` (rebuilt each
compile, not serialised), keyed by the guard expression. `first_test` is read against
the state the loop is entered with, `every_test` against the converged loop head,
which covers every test of the guard. The reading is dry (`RangeMode::Measure`) and
shape-free: it names no counter and no step, and the question of whether a guard
bounds a trip count is `hir_analyses::loops::short_trip`'s.

Only the converged stamping round files, and a guard interpreted twice in one run
(a `try` body replayed under its catch state) joins its two readings. Two writers,
each through its own door: `range` replaces the table (`set_loop_guard_ranges`),
`nonneg_params` extends it (`extend_loop_guard_ranges`) with the parameter-seeded
re-interpretations, whose entry for a guard supersedes the intraprocedural one —
the seed is the premise every visible call site proves. An absent entry refines
nothing.

### Sibling stamp source: lowering-time length-bound elision

The same `check` field is also stamped **at lowering** by
`hir_builder/bounds/` (`check_index_access`), the two sources composing
because both only ever write `Elided`. Alongside the constant-interval
proof for static arrays, that pass carries a **symbolic length bound**
(`BoundsScope::len_bound`): an index local recorded strictly below
`length(place)` — propagated from `for (i of 0..arr.length)` or an
`if/while (i < arr.length)` guard. A **dynamic** `arr[i]` elides when the
scope proves both `0 <= i` (a numeric lower bound) *and* `i <
length(arr)` against the **same** array place (`PlaceKey`). This reaches a
dynamic `T[]` through a *symbolically-tracked index binding* — the shape no
interval or dominance proof reaches; `bounds_redundancy` (a different offset on
the same base), `relational` (a chain of variable relations) and
`loop_bounds_hoist` (a counted loop over a runtime bound, hoisted once) each
reach a different one, and the `range` interpreter below never reaches any
(guarantee 5). Its soundness rests on the same reassignment
invalidation the numeric range uses, plus two length-specific kills:
reassigning the array binding drops every bound against its length, and
any call / constructor / `await` in scope drops **all** length bounds
(the callee may reallocate the buffer). See [soundness section](#soundness)
point 5.

---

## The abstract interpreter

Split across the `range/` submodules:

| Module | Role |
|---|---|
| `mod.rs` | Entry `run` + per-function `RangeCtx`: poison set, buffer counts, local type-ranges, widening thresholds, `param_ranges` (the parameter seeds only the interprocedural `nonneg_params` re-run supplies — empty on the intraprocedural pass, where a `Param` read is ⊤), `callees` (the conditional return summaries a `Call` reads, with the method table that resolves a call to the function a summary is keyed by; its premise is checked against the site's own argument intervals), the `nonneg` recording map drained into `HirProgram::nonneg_values`, and `ret_ranges` — every `return` value's interval **unfiltered**, which is what the summary producer narrows a premise candidate against |
| `ctx.rs` | `RangeCtx` (the per-function read-only context and its interior-mutable recording channels) and `RangeMode::{Measure, Stamp}`: only a `Stamp` round records verdicts or elides |
| `callees.rs` | `CalleeSummaries`: the published summaries plus the `(class, method)` → `FunctionId` table; `summary_of` / `return_range` resolve a `Call` target through `HirCallTarget::named_function` and refuse any target that does not name one body; `restricted_to` cuts the table down to a body's named callees, so a derivation under it can read nothing else |
| `env.rs` | The abstract state `Env = HashMap<LocalId, Interval>` + `env_get` / `env_set` / `join_env` / `widen_env` |
| `axle_hir_facts::int::ty_range` | The declared-integer-type value window (`int_type_range`) and the wrap clamp `env_set` confines every stored interval to (`fit_or_top`) |
| `interp.rs` | Structured statement interpreter (`exec_block` / `exec_stmt`) + the loop fixpoint (`run_loop`) |
| `narrow.rs` | Refines the env by a branch condition: `narrow_true` / `narrow_false` over `Local <cmp> expr`, `&&` (true edge) and `||` (false edge); a condition that writes is not read (`condition_is_write_free`) |
| `remainder.rs` | `x - (x / d) * d` over one integer type with `x`, `d` pure leaves reads as `x % d`; `arith_binary` is the arithmetic transfer both evaluators call |
| `try_catch.rs` | The states a `try` statement's handlers and `finally` start from (`exec_try_catch`) |
| `jumps.rs` | Where `break` and `continue` send the environment: one jump frame per loop body (and per `try` with a `finally`), joined per target |
| `eval.rs` | The expression evaluator (`eval`) — threads embedded writes, stamps index sites |
| `eval_pure.rs` | Read-only sub-expression evaluator for range bounds / loop-guard RHS and for the stored values of a sealed table (no embedded write); a cell of a sealed table reads its element interval, as in `eval` |
| `collect.rs` | the per-body scans the interpreter starts from: `collect_poisoned` (locals whose address is taken, demoted to ⊤), `collect_rewritten_params` (parameters the body writes or whose address it takes, dropped from the seeds), `collect_widen_thresholds` (the widening ladder, see [widening](#fixpoint-with-threshold-widening)) |
| `carry.rs` | Writes a converged interval onto the node that carries it (`Div`/`Mod` operand, call argument, narrowing cast), on the `Stamp` round only |
| `loop_guard.rs` | The operand intervals of a `while` guard, read at loop entry and at the converged head, filed through `RangeCtx::mark_loop_guard` |
| `place.rs` | `maybe_elide`: writes the `Elided` stamp on an index site whose `HirLenSource` is a constant the interval fits |
| `sealed_tables/` | The element interval of every array table nothing but its own name can reach — see [below](#element-intervals-of-sealed-tables); `RangeCtx::element_ranges` holds the result |

`nonneg_params` (`hir_analyses/arithmetic/nonneg_params/`) is the interprocedural tier
built on this interpreter rather than a second one: for a free function whose
every reference is a direct call it can enumerate, it seeds `param_ranges`
with the join of the callers' proven argument intervals and re-runs the same
interpretation over the callee body. See
[`../lowering-stamps.md`](../lowering-stamps.md) for its visibility proof — the
conditions under which "every caller is visible" actually holds.

### The environment (`env.rs`)

`Env` is a map `LocalId → Interval`, **canonical**: an absent key means
⊤ (unknown). ⊤-valued keys are never stored, so map equality is a sound
fixpoint test and the state stays bounded. Everything over-approximates:
a local that is absent, or poisoned, reads as ⊤ and therefore can never
be proven in bounds — its index stays `Checked`.

- `join_env` keeps only the **intersection** of keys: a key present in
  one side has ⊤ on the other, so its join is ⊤ and is dropped.
- `env_set` confines the stored interval to the local's **declared
  integer width** before storing (the two's-complement store clamp,
  see [soundness](#soundness)).

### Forward interpretation (`interp.rs`)

`exec_block` threads `env` left-to-right through the statements and the
trailing block expression. `exec_stmt` handles the full `HirStmtKind`
surface structurally:

- **straight-line code** threads the env through;
- **`if`** interprets both arms from a cloned entry env — narrowed by the
  condition on the taken arm and by its negation on the other, when the
  condition stores nothing (`narrow.rs`) — and `join_env`s the two exits at
  the merge. That is what carries `m = v - (v / 17) * 17; if (m < 0) { m += 17; }`
  to `[0, 16]`: the remainder is `[-16, 16]`, the correction runs on `[-16, -1]`
  and lands on `[1, 16]`, the fall-through holds `[0, 16]`. The negation is
  taken over integer comparisons only (a float `NaN` makes both a comparison
  and its negation false);
- **`while` / `do-while` / `for` / `for-of`** run to a fixpoint
  (`run_loop`), then stamp the body once with the converged loop-head
  invariant;
- **`break` / `continue`** record the env into the innermost loop body's
  jump frame (see [jumps](#where-a-jump-lands));
- **`try/catch`** starts each handler from the pre-try env **with every
  local the try block writes forgotten** (a throw can leave the block at any
  point, and only the locals it never writes are known to hold their pre-try
  value), then joins; a `finally` is stamped under the fall-through state
  joined with the pre-try env minus everything the try block *and* the
  handlers write — the state that covers an uncaught throw, a `return` and a
  loop jump as well;
- **`match` / ternary / null-coalesce** clone the env per branch and
  join;
- **compiler-inserted releases** (`Free`, `DropArray`, `ReclaimSlot`, …)
  carry no tracked write and pass the env through unchanged — the arm is
  exhaustive, so a new `HirStmtKind` breaks the build (CONV-003 discipline).

### Where a jump lands

A structured interpreter threads one environment left to right, and a jump
is the one statement whose state does not go to the statement after it:
`continue` reaches the loop's next step and `break` the statement after the
loop. `jumps.rs` gives each loop body a frame; `break` and `continue` join
the env into the innermost one, and the loop takes it back:

| Jump | Joined into | Before |
|---|---|---|
| `continue` in `while` / `for-of` | the state that reaches the loop head | — |
| `continue` in a C-style `for` | the state the update runs on | the update |
| `continue` in `do-while` | the state the guard is evaluated on | the guard |
| `break` | the post-loop state (`run_loop`, with the entry and the body exit) | — |

> **Unverified:** the frame structure (`jumps.rs`: one frame per loop body, a
> `try` with `finally` replaying its jumps) is confirmed, and the C-style `for`
> row matches the `jumps.rs` module doc. The `do-while` guard row is not
> confirmed against `jumps.rs`.

A `try` with a `finally` opens a frame of its own: a jump that leaves it runs
the `finally` first, so the frame's jumps are replayed through the `finally`
body (unstamped) and only then handed to the enclosing loop's frame.

The env still flows past the jump to the next statement, which that
statement cannot be reached from — a wider state there, never a wrong one.
The failure the frames close is the other direction: left on the
fall-through path, a `continue` never reaches the loop head, a local it
carries past a later assignment keeps the value that assignment gives, and
the fixpoint converges on an interval the program leaves. That interval
reaches codegen as an `assume` on a call argument, which every level that
runs an LLVM pass is entitled to fold the callee against.
`optimize/range_jump_states_reach_their_target.axle` holds one function per
row of the table plus the `catch` and `finally` entries, and
`opt_floor_equivalence` sees each of them differ between `-O0` and `-O2`
without the frames.

### Expression evaluation (`eval.rs`)

`eval(ctx, env, expr, mode)` computes an expression's abstract
`Interval` **while threading the environment through every embedded
write** — Axle assignments / `++` / compound ops are expressions, so an
`arr[d += C]` must see the post-increment value. Key rules:

- `IntLiteral(n)` → `[n, n]`; `Local(id)` → `env_get` (⊤ if poisoned /
  absent).
- `+ − × << unary‑` → the interval transfer, then **`fit_or_top`**: the
  math interval is a sound value bound only when it wholly fits the
  result type (no wrap possible); otherwise ⊤.
- `x % C` (literal `C`) → `rem_const`; `x & maskLit` → `and_mask`.
- `Cast` — `IntWidening` keeps the value exactly; `IntTruncation` keeps
  it **iff** the operand already fits the narrower type (`fit_or_top`);
  every other cast → ⊤ (a `_` default: any cast kind added later reads as
  ⊤, never a wrong range).
- `Index` — descend into receiver + idx, then (in `RangeMode::Stamp`)
  `maybe_elide`: if the access's stamped `HirLenSource` is `Const(N)` and
  the index interval `fits_index(N)`, write `Elided`. The value of the read is
  ⊤, except for a cell of a [sealed table](#element-intervals-of-sealed-tables),
  whose join over its writers is kept when it fits the type the read is typed at.
- `Call` — descends into the arguments, then reads the callee's
  [conditional return summary](#conditional-return-summaries). A call stamped
  as a signed `min` / `max` (`CallEffect::int_extremum`, written where the
  primitive method is resolved) returns one of its two arguments, so its value
  is `Interval::min_with` / `max_with` over theirs and no summary is read;
  `x.min(7)` on an unbounded `x` is `(-∞, 7]`.
- containers (`*Alloc`, `StructInit`, …) descend to reach nested
  index sites but yield ⊤ as their own value.

`eval_pure` is the read-only twin used for `for-of` range bounds and the
RHS of a loop guard — where no store is expected. Best-effort: any shape
it does not model yields ⊤ (a wider bound), and its saturating arithmetic
only over-approximates, so a bound it returns is never tighter than
reality.

### Loop-guard narrowing (`narrow_true`)

Where the guard provably dominates the body (a `while` / `for` head,
never a `do-while` tail), the body env is refined under "condition is
true": `while (j < N)` lets the body see `j <= N-1`. Only the simple
`Local <cmp> expr` (and its mirror `N > j`) and `&&` shapes tighten a
range via `Interval::meet`; every other condition leaves the env
unchanged (sound — a missed refinement only keeps a wider, still-valid
range).

### `for-of` induction seeding

A `for v of lo..hi` seeds `v` to `[lo, hi-1]` (exclusive) or `[lo, hi]`
(inclusive) each round, **only** when the loop body never writes `v`. A body
reassignment would break the loop-control range assumption. The seed mirrors
the demotion in [`../lowering-stamps.md`](../lowering-stamps.md#master-table-of-stamps).
This is the common `for i of 0..arr.len { arr[i] }` elision.

---

## Element intervals of sealed tables

`count[table[i]]` is in bounds when every cell of `table` is below `count.length`
— and for a local `table` whose only writer is `table[i] = (x >> 30) & 3` that is
a fact about the **program**, not about any loop: each cell holds what the
initializer put there or one of the stored values, so the join of the two bounds
any read of any cell, whatever order the stores run in. `sealed_tables` computes
that join once per function, before the interpretation starts, and the `Index`
read transfer returns it.

**Sealed.** A table qualifies when it is declared exactly once, in this function,
by an initializer whose cells are known — `T[n](v)` (every cell `v`) or a literal
naming every cell — over an integer element type; and every occurrence of the
local anywhere in the body is one of four positions:

| Position | Why it is harmless |
|---|---|
| `t[i]` read | reads a cell |
| `t.length` | reads the count |
| `t[i] = v` | the one write whose value is known — joined into the table |
| the compiler's release (`Free`, `FreeArray`, `DropArray`, `DropOwnedObject`) | ends the life, reads no cell |

The check is a **count**, not a catalogue of bad uses: all occurrences of the
local are tallied, the occurrences in those four positions are tallied again, and
the table is sealed when the two agree. A use nobody listed — a call argument, a
`return`, a cast to a raw pointer, a spread, a `for-of` source, a whole-table
assignment, the destination or source of an `ArrayFill` / `ArrayCopy` /
`ArrayMove` idiom, a vector builtin's buffer, a `NewArray` `supersedes` source
— is an occurrence nobody sanctioned and unseals by construction. Three uses are
not occurrences of the local and are named: a closure capture, `&t[i]` (the local
sits in a sanctioned position, but the address opens a write channel), and the
compound / `++` update of a cell (its result depends on the old cell, so it
cannot be joined). A lambda that was never hoisted is code this pass cannot read,
and unseals every table of its function. `new T[n]` is never a table: its
cells hold whatever the allocator left.

**The element interval.** The element interval is the kernel's join with the
width discipline, over the initializer and every store
([domains](../../../overview/kernels/domains.md#storage-cells)).

Each store value, and the initializer, is evaluated by the ordinary evaluator
(`sealed_tables/unbound.rs`, one copy per value) under an **empty environment**, so a value that depends on a local contributes
the whole window: the answer is wider than any flow-sensitive one and therefore
sound at whichever point the store runs. A store that reads a table
(`t[i] = t[j] + 1`) reads it as ⊤ for the same reason, which widens that table to
its window — one pass is enough because no table's interval feeds another's. An
entry equal to the element type's window says nothing and is not kept.

**A table that reads itself.** `ways[a] = (ways[a] + ways[a - c]) % M` — the
dynamic-programming recurrence — stores a value computed from the table's own
cells, which the paragraph above reads as ⊤. Its interval cannot be derived in one
pass, only checked: `sealed_tables/inductive.rs` proposes an interval `C` and keeps
it when the cells start inside `C` and every store, evaluated with each cell read
as `C` and confined to the cell width, lands inside `C` again. Each cell holds the
initial contents or a stored value, and a stored value is computed from cells
already in `C`, so `C` holds at every moment whatever the order, count or
reachability of the stores.

The proposals are the magnitudes the body itself pins values to — the widening
ladder's `% C` and `& mask` rungs (`RangeCtx::widen_thresholds`) — as `[0, m]`
then `[-m, m]`, smallest first, at most `PROPOSAL_LIMIT` magnitudes. Only a sealed
table whose first-pass join said nothing and whose stores read a cell of it is
tried. Two consequences of checking rather than trusting:

- the non-negative form is refused when a cell can start negative, or when the
  sum of two cells can wrap the cell type (the wrapped sum is negative; a signed
  remainder is below the modulus in magnitude whatever it divides, so only the
  symmetric form survives);
- a body with no modulus proposes nothing, and a store that climbs
  (`t[i] = t[j] + 1`) is inductive at no proposal.

What it buys is the unsigned remainder: with the cells in `[0, M - 1]` the dividend
`ways[a] + ways[a - c]` is non-negative, so both operands of the `%` are recorded
and codegen emits `urem` instead of the signed multiply-high sequence — a 128-bit
product that a `<2 x i64>` vector has no instruction for. Guarded by
`optimize/modular_table_recurrence_proven.axle` and its control
`optimize/modular_table_recurrence_negative_keeps_signed_rem.axle` through
`crates/6-tools/axle_cli/tests/integration/modular_table_rem_ir.rs`, and by the
recurrence tests in `crates/2-sema/axle_sema/src/hir_analyses/bounds/range/sealed_tables/tests.rs`.

**Window.** One writer, `sealed_tables::element_ranges`, called from the one place
a `RangeCtx` is built (`interpret_function`, so the interprocedural re-run recomputes
it under its own parameter seeds). The result is part of that context: complete
before the first expression is evaluated, read-only after. It is not a stamp on
the HIR — nothing downstream reads it, and the facts it enables reach codegen as
the existing `Elided` policy and `nonneg_values` entries.

**Which way conservative runs.** A table that fails to seal reads ⊤ — the
pre-existing answer — so every failure costs an elision and none costs safety.
Held by the unit tests in
`crates/2-sema/axle_sema/src/hir_analyses/bounds/range/sealed_tables/tests.rs`
(one per unsealing use) and by
`optimize/array_element_range_covered.axle` with its two controls
`array_element_range_uncovered_escapes.axle` and
`array_element_range_uncovered_wide_store.axle`, whose runtime halves exit through
the trap a wrong elision would remove (`array_element_range_ir`).

## Conditional return summaries

`super::return_summary` publishes, per function, `HirReturnBound { premise,
result }` — what the return value is proven to be **given** an interval its
integer parameters stay within. `eval`'s `Call` arm reads it and checks the
premise against the intervals that site proved; one integer argument outside it
and the result is ⊤. The result is also confined to the call's own integer type:
an interval the type could not hold would wrap on the way out, so it reads ⊤.

Why conditional: an unconditional interval for a mixer is ⊤ and says nothing.
`(s * 48271) % M` is non-negative only when `s` is (a signed `%` takes the
dividend's sign) and the product only fits when `s` has a ceiling. The premise
carries both halves, the callee assumes it, and the caller proves it.

What it unblocks is a **cycle**: `s = mix(s, …)` in a caller's loop feeds the
argument from the callee's own return, so a `Call` read as ⊤ leaves the local
unbounded from the second iteration on, the join over the callee's call sites is
never complete, and its parameter is seeded at no number of tours.

**The join covers both return carriers.** A function hands its value back
through an explicit `HirStmtKind::Return(Some(e))` *and* through the body's
lifted tail expression in `HirBlock::result` — lowering puts any trailing
expression statement there, because the AST carries no "had a semicolon" flag.
The tail is not a `HirStmt`, so a statement walk never reaches it, and a producer
that walks statements joins over a **proper subset** of the returns while
believing it has them all. That is a false summary, not a weak one:
`if (x < 0) { return 0; }` followed by a tail `x + 3` publishes `[0, 0]`, and a
caller indexing with the result drops a bounds check on an access that is out of
bounds. So the set comes from `axle_hir::query::return_sites`, which both the
recorder (`interp::exec_function_body`) and the consumer ask, and a
`debug_assert` in `interpret_function` holds the two to the same list. Locked by
`return_summary_tail_ir` over
`return_summary_tail_{covered,unproven}.axle`, whose halves fail in opposite
directions without it.

**Methods.** A summary is keyed by the `FunctionId` that runs, so a class method is
summarised by the same loop as a free function and read through the `(class,
method)` slot a `Method` call names (`CalleeSummaries`, built from
`HirProgram::method_functions` because the interpreter holds the bodies mutably).
That is sound for three reasons. Dispatch on a class is static
([`../../typing/type-narrowing.md`](../../typing/type-narrowing.md)), so a slot is
one body whatever the receiver's runtime class and no override can run in its
place; the pair `(class, method)` is one `FunctionId` after monomorphisation, and a
template body (`type_params`, `is_template_body`) is never summarised. A
`TraitMethod` and an `Indirect` callee select their body at run time, so
`named_function` answers `None` and the call reads ⊤. And the receiver is no
integer parameter: it takes part in neither the premise nor the derivation, and
a field it holds reads ⊤ in the body, so a result that depends on one is not
bounded and not published.

**An unconditional summary beats a conditional one.** When the body proves a
result under premise ⊤ — no assumption about its arguments — and that result lies
inside what the modulus ladder proved, the summary is published with premise ⊤.
A `wrap` that folds any integer into `[0, C-1]` has to answer for the negative
argument its caller holds, which the `[0, +inf)` premise of the ladder refuses.
The upgrade is taken only on containment: a mixer `(s * a) % M` is `[0, M-1]` for
a non-negative seed and `[-(M-1), M-1]` for any, and replacing the first by the
second would lose the sign a caller's loop carries across its back edge.

**A parameter the body writes is not seeded.** A seed describes the parameter on
entry and a `Param` read answers it for the whole body; the interpreter tracks
the writes of locals only. So `v = v - 4; return v % 8;` read `v` at the caller's
`[4, 7]` and published `[0, 7]`, a bound the body breaks. `collect_rewritten_params`
drops from the seeds every parameter the body assigns, updates or takes the
address of — in `interpret_function`, so the premise probe, the interprocedural
seed and the intraprocedural pass all share it. Locked by
`optimize/param_rewritten_return_keeps_trap.axle` against
`param_read_only_return_needs_no_trap.axle`, and by `remainder_method_index_needs_no_trap.axle`
against `remainder_method_unbounded_index_keeps_trap.axle`, through
`crates/6-tools/axle_cli/tests/integration/return_summary_ir.rs`; the sema-level
halves (same-named methods of two classes, recursion, the conditional mixer) are
in `crates/2-sema/axle_sema/src/tests/method_return_summary.rs`.

**The first summary.** `nonneg_params`' tour derives a summary even when it has no
seed to apply and no summary to consume; otherwise a program whose only
interprocedural fact is a return bound would never publish one.

**Derived again only when a callee moved.** A summary is a function of the body and of
the summaries of the functions it calls by name, and nothing else: `ReturnSummaries`
derives each function under a `CalleeSummaries` restricted to those callees
(`hir_analyses/shared/callee_lists.rs` names them, once per run), and remembers the restricted table
it derived from. A later tour that finds every named callee's summary unchanged skips
the function, because the answer would be the same one. Two facts hold this: the
derivation interprets a throwaway clone of the body, and the `Elided` stamps the
re-interpretation of the real body writes are never read back for an interval. A missed
invalidation would cost precision and never soundness — each published summary is a
true premise-to-result claim on its own, and a looser one is not a false one.

The premise candidates come from the body's own modulus ladder — the same rungs
the widening section uses — largest first, capped, with `[0, +inf)` last for a
body with no modulus. Nothing is published until the body **reproduces** the
premise (`result ⊑ premise`): that assume-guarantee step is what lets a caller's
own loop fixpoint carry the bound across an iteration. Recursion needs no special
case, since a callee with no summary yet reads ⊤ and a cycle's return join is
therefore ⊤, which is never published.

---

## Fixpoint with threshold widening

`run_loop` solves each loop to a fixpoint over the environment, then
stamps its body once with the **converged loop-head invariant** — an
over-approximation of every iteration's state, which is what makes an
elision *inside* a loop sound.

```
head ← entry (+ induction seed)
repeat up to WIDEN_ROUND_LIMIT (32):
    body_exit ← transfer(head)            # one dry iteration (RangeMode::Measure)
    cand      ← join_env(head, body_exit) # (+ re-seed induction)
    widened   ← widen_env(head, cand)     # the termination lever
    if widened == head: converged; break
    head ← widened
stamp_head ← converged ? head : ⊤ (empty env)   # cap exhaustion ⇒ no elision
transfer(stamp_head, RangeMode::Stamp)        # the real stamping pass
```

Plain interval widening (`Interval::widen`) pushes any outward-moving
endpoint straight to ∓∞, so the ascending chain stabilises in one step.
That is too blunt for the workloads that matter: a bound a **modulus or
mask re-establishes every iteration** would be thrown away.

**Threshold widening** (`Interval::widen_thresholds`) fixes that. The
per-function `widen_thresholds` ladder (collected once in
`collect_widen_thresholds`) holds, for every `x % C` in the body, the
landmarks `C-1` / `-(C-1)`, for every `x & mask`, the value `mask`, and —
for every call to a function carrying a conditional return summary
(`super::return_summary`) — that summary's premise and result endpoints.

That last rung is what spans a **caller/callee** pair. The modulus that
confines a value often lives in the callee while the loop carrying it
across iterations lives in the caller, and the caller may have no modulus
of its own: `drive`'s `s = mix(s, …)` enters the loop inside `mix`'s
premise and the call returns inside it, but without a rung there the
widening sends `s` to ∓∞ on the first back edge, the next round's argument
fails the premise, and the fact is lost for good. The ladder has to cover
both sides of the call.

An outward-moving endpoint snaps to the **tightest threshold still
covering the new value** instead of jumping to ∓∞. So for the classic LCG

```
seed = 12345;
while (true) {
    seed = (seed * 1103515245) % 2147483647;   // pinned to [0, M-1] each iter
    x = arr[seed % 20000];                      // ∈ [0, 19999] ⊂ [0, 20000)
}
```

the `hi = M-1` landmark stops `seed`'s widening at `2147483646` rather
than `+∞`, keeping `seed` provably non-negative; `seed % 20000` then fits
`[0, 20000)` and the bounds check is elided. On top of the ladder,
`widen_env` clamps the widened result back up to `[0, +∞)` **when the
post-join value is non-negative**, preserving the `lo = 0` of a
non-negative induction.

Both refinements stay **sound** (the result ⊒ both inputs) and
**terminating** (each endpoint climbs a finite ladder `{concrete} ∪
thresholds ∪ {∓∞}` monotonically, so the ascending chain stabilises).
`WIDEN_ROUND_LIMIT` (in `interp.rs`) caps the rounds. Exhausting it falls
back to the ⊤ stamping head, so every index stays `Checked`: sound, and
just unoptimised.

---

## Soundness

A wrongly-elided bounds check is a memory-safety hole (an OOB read/write
with the trap removed), so the analysis is conservative *by
construction*. Six load-bearing guarantees:

1. **⊤ is the default everywhere.** An unmodelled expression, an
   untracked / poisoned local, or a loop that fails to converge yields ⊤,
   which never `fits_index` any length. The pass writes `Elided` only on a
   positive proof, `Checked` never.

2. **Two's-complement wrap clamp (`fit_or_top`).** Axle integer `+ − × <<
   unary‑` **wrap** in two's complement (codegen emits `add` / `mul` with
   no `nsw`), so a math interval that overflows the result type is *not* a
   sound value bound — the wrapped concrete value can land anywhere,
   negatives included. `fit_or_top` keeps the interval only when it wholly
   fits the type; otherwise ⊤. This is why the i64 LCG elides but the same
   LCG at i32 width does not (`seed * 1103515245` overflows i32
   immediately → ⊤ → the modulo is symmetric → the index is not provably
   non-negative → `Checked`).

3. **Store-side width clamp (`env_set`).** The twin of `fit_or_top` on the
   store path: an interval written to a local is first confined to the
   local's declared integer width. An accumulator widened to `[1, +∞)` and
   stored in an `i32` does not stay `[1, +∞)` — the concrete value wraps
   and can be negative — so it collapses to ⊤. This is what makes a later
   `x % C` / `x & mask` on a *stored* local sound. (`local_ranges` is
   built from each `HirLocal`'s declared type via `int_type_range`.)

4. **Address-of poisoning.** A local whose address is taken (`&local`)
   opens a store channel this value-blind pass cannot follow, so it is
   demoted to ⊤ for the whole function (`PoisonCollector`, mirroring
   `div_guard` / `index_signedness`). `env_get` masks even a stored value
   for a poisoned local.

5. **Length read off the stamp, not re-derived.**
   The length `N` proven against is the access's own
   [`HirLenSource::Const(n)`](../lowering-stamps/bounds-and-length.md) — the
   field codegen dispatches its own guard on — so proving `idx < N` bounds the
   very allocation the `inbounds` GEP is built against, and the two cannot
   name different lengths for one buffer (CONV-001). It is read, never
   reconstructed from `receiver.ty` plus a locals lookup: that reconstruction
   would be a second opinion beside the stamp, and it would also stop at what
   the *type* still says, which is nothing for a field-rooted receiver even after
   `field_len` folded its count.

   A `Header` length is a runtime value this interpreter has no numeral for,
   and an `Unknown` one is no length at all. Both stay `Checked`.

   This interpreter never elides a runtime-length `T[]`. The lowering-time
   *symbolic* length bound (see
   [#sibling stamp source](#sibling-stamp-source-lowering-time-length-bound-elision))
   reaches the shape a symbolically-tracked index binding gives. The
   [`relational`](../relational.md) pass and `loop_bounds_hoist` each reach
   their own shapes, and every one proves `i < length(arr)` against the array's
   own runtime header rather than a compile-time `N`.

6. **A cell interval is claimed only for a table no one else can write.** The
   `Index` read returns a join over writers, so it is sound exactly when the
   writers it joined are all the writers there are. The tally in
   [sealed tables](#element-intervals-of-sealed-tables) makes that a property of
   the whole body rather than of the uses someone thought to forbid: a new way to
   name the local is an unsanctioned occurrence, and a new expression variant
   must be classified (the match is exhaustive).

---

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Runtime-length `T[]` index | not reached by this interpreter (soundness point 5) | `loop_bounds_hoist`, [`relational`](../relational.md) |
| Callee with no statically known body | verdict `Unknown`: its `assume` is kept, so no elision is gained | `arithmetic/assume_utility/verdict.rs` `direct_uses` |
| Table with an unsanctioned use | unsealed, so every read is ⊤ | `bounds/range/sealed_tables/mod.rs` sanctioned positions |

---

## See also

- [interval-domain.md](interval-domain.md) — the lattice, transfer functions, saturation
- [bounds-dom.md](bounds-dom.md) — identical-guard elision (no value proof)
- [div-guard.md](div-guard.md) — signed div/mod guard elision using divisor predicates
- [`../relational.md`](../relational.md) — the relational bounds engine that closes what range cannot
- [`../lowering-stamps.md`](../lowering-stamps.md) — sibling per-node stamps
- [`../../../overview/crate-layout.md`](../../../overview/crate-layout.md) — the L0 kernel
- [../value-range.md](../value-range.md) — parent index
