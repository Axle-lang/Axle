# Loop and function-call facts

**What.** Four stamps that decide how a loop is unrolled and vectorised, whether
its iterations get their own arena scope, whether a loop-resident `if` is a
data-dependent choice, and whether a function's implicit tail expression is
returned.

**Why.** Each one changes the emitted loop shape. An unroll directive that is
wrong costs speed, but an arena scope that is wrong frees memory a later iteration
still reads. The tail stamp decides whether a value reaches `ret`, and a wrong
answer there is invalid IR. Codegen reads each fact and never re-derives it
(CONV-001).

**How.** Each stamp is written by one sema pass and read by one codegen function:

```text
loop_unroll          ──▶ HirLoopMeta.unroll_directive ──▶ loops::vectorize_hint_from_directive ──▶ !llvm.loop metadata
loop_arena_scope     ──▶ HirLoopMeta.arena_per_iteration ──▶ loops::builder::HirLoopBuilder::with_arena_scope ──▶ mark / reset at each exit
unpredictable_branch ──▶ HirProgram.unpredictable_branches ──▶ stmt::if_stmt::attach_hints ──▶ !unpredictable on the cond_br
tail_expr            ──▶ HirFunction.tail_expr_returns ──▶ functions::emit_body::lower_body ──▶ tail ret or fall-through
```

| Question | Section |
|---|---|
| Why is this loop unrolled, or not vectorised? | [`loop_unroll`](#loop_unroll), [`short_trip`](#short-loops-bounded-by-an-interval-short_trip), [boost refused](#when-the-random-access-boost-is-withheld) |
| Why does the loop not rewind its arena each turn? | [`loop_arena_scope`](#loop_arena_scope) |
| Why is there no `!unpredictable`? | [`unpredictable_branch`](#unpredictable_branch) |
| Why is the last expression not returned? | [`tail_expr`](#tail_expr) |

## The stamps at a glance

| Stamp | Field | Writer pass | Reader (codegen) | Meaning |
|---|---|---|---|---|
| `loop_unroll` | `HirLoopMeta.unroll_directive: LoopUnrollDirective` | `hir_analyses::loops::loop_unroll`, refined by `hir_analyses::loops::short_trip` | `loops::lowerers::vectorize_hint_from_directive` | how the loop is unrolled or vectorised |
| `loop_arena_scope` | `HirLoopMeta.arena_per_iteration`, `HirLoopMeta.arena_finalizers_per_iteration` | `hir_analyses::memory::loop_arena_scope` | `loops::builder::HirLoopBuilder::with_arena_scope` (`while`, `do-while`, C-style `for`); `RangeLoopPlan::scope` (`for-of` over a range), both built by `IterationScope::of`; both park the mark on `ctx::emit_state::LoopContext` | each iteration rewinds the arena at its exits |
| `unpredictable_branch` | `HirProgram.unpredictable_branches: HashSet<HirNodeId>`, keyed by the `if`'s condition node, read as `BranchPredictability` | `hir_analyses::loops::unpredictable_branch` | `stmt::if_stmt::attach_hints` | the branch's outcome follows loaded data; keep it a conditional move |
| `tail_expr` | `HirFunction.tail_expr_returns: bool` | `hir_analyses::effects::tail_expr` | `functions::emit_body::lower_body` | the implicit tail value is routed into a real `ret` |

**Two more loop facts these rules read.** Both sit on the same `HirLoopMeta`:

| Field | Writers | Read by |
|---|---|---|
| `trip_count: HirTripCount` | `trip_count`, then `range` (tightens a `for-of` only) and `short_trip` | `loop_unroll`, the back-edge weight in codegen |
| `role: LoopRole` | the `auto_vectorize` transform, `VectorMain` on the loop it emits | `loop_unroll` |

Guard: `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_unroll/decide/tests.rs`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/loops/short_trip/tests.rs`,
`crates/3-codegen/axle_codegen_lowering/src/loops/tests.rs` (directive to hint).

Where each pass sits in the analyses table
(`crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs`):

| Pass | Tier | Requires | Placement |
|---|---|---|---|
| `loop_arena_scope` | mandatory | none | after `alloc_routing`, before `trip_count` |
| `trip_count` | mandatory | none | before `loop_unroll`, which reads its stamp |
| `loop_unroll` | mandatory | `trip_count` | after `loop_arena_scope` |
| `main_signature` then `tail_expr` | mandatory | `tail_expr` requires `main_signature` | after the bounds and fault rows |
| `short_trip` | optional | `loop_unroll`, `nonneg_params` | after `nonneg_params`, which fills the intervals it reads |
| `unpredictable_branch` | optional | `accessor_coalesce`, `narrowing_roundtrip` | after the rewriters, so it sees the final conditions |

## `loop_unroll`

Combines the source-level `@vectorize` or `@unroll` annotation with the heuristic
detectors into one sema-decided directive per loop. The detectors cover a small
trip count, a nested loop, a non-affine indexed read, and a strided-scatter shape.

Stamps `meta.unroll_directive` on the shared `HirLoopMeta` that every loop payload
carries (`HirForOfStmt`, `HirWhileStmt`, `HirDoWhileStmt`, `HirForLoopStmt`). The
variants are:

| Variant | Emitted as (`!llvm.loop`) | Produced when |
|---|---|---|
| `Inherit` | nothing; LLVM decides | no rule applies (the default) |
| `Source(hint)` | the author's `@vectorize` / `@unroll` | the source annotation is present; it always wins |
| `Disable` | `llvm.loop.unroll.disable` | a small `0..K` range wraps a heavy inner loop |
| `Boost(n)` | `llvm.loop.unroll.count = n` | a gather loop (random access) or a vector main loop earns the boost |
| `NoVectorize` | `llvm.loop.vectorize.enable = false` | the trip count is provably below the vector floor, the loop is a strided scatter (`while`, `do-while` and C-style `for` only), or `short_trip` bounded a counting `while` from its guard intervals (see below) |

The rules run in order and stop at the first yes
(`hir_analyses/loops/loop_unroll/decide.rs`). For a `for-of`:

1. the source annotation;
2. a small `0..K` range over a heavy inner loop, which is `Disable`;
3. a trip count below the vector floor, which is `NoVectorize`;
4. a non-affine indexed read in a cheap, call-free body, which is `Boost`;
5. otherwise `Inherit`.

The nest test precedes the short test because a short outer loop around a heavy
inner one is also "too short to vectorise", and answering that first would
leave the outer unroll the cap exists to stop.

For a `while`, `do-while` or C-style `for` there is no induction local, so the
random-access boost never applies. The rules are the annotation, the trip-count
floor, the vector main loop that `auto_vectorize` emitted (which gets the interleave
boost), a strided scatter, and then `Inherit`. The pass runs after `auto_vectorize`,
so it, not the transform, decides the vector loop's interleave factor.

**The read-modify-write target.** The non-affine-read detector counts a
read-modify-write target as a read. Examples are `a[v] += 1`, `a[v]++`, and the
`a[v] = a[v] OP x` long-hand that sema rebuilds into the same node. The slot is
loaded before it is stored, which is exactly the cache-missing load the boost covers.
A plain store target (`a[v] = x`) does not count, because nothing is loaded through it.

**A second induction is not a scatter.** `LoopInductions::class_of`
(`axle_sema_facts::place::index`) reads the loop variable as walking the table in order and any other local as a
scatter. A counter the body advances by a literal once per turn
(`source = source + 3` beside `for (x of 0..width)`) walks it in order as well, so
the detector asks the set `axle_sema_facts::place::induction::LoopInductions::of_loop`
builds, which also holds the *followers* found in the body. A local
is a follower when one top-level statement steps it by a literal (`x = x + c`,
`x = c + x`, `x = x - c`, `x += c`, `x -= c`, `x++`, `x--`), no other statement
writes it or takes its address at any depth, and the body does not declare it.
Without that, a stride-3 colour conversion took `GatherBody`, and the unroll
factor multiplied the width LLVM had already chosen for the vector loop.

Two sets, one question. `LoopInductions::own` holds the loop variable alone: it serves
`gather_prefetch`, which re-emits the index at a later iteration and can substitute
`variable + k` for the variable but not for a follower. `LoopInductions::of_loop` serves
the unroll detector, which only reads the verdict.

### Short loops bounded by an interval: `short_trip`

`trip_count` proves a bound for a literal range, for a `for` range whose bound is a
read of a bounded slot the function never writes (`AtMost` the window's ceiling, through
`BoundedSlots`) and for a doubling `while`, and runs before the interval analyses exist. A loop such as
`while (i <= n) { …; i = i + 1 }` whose `n` is a parameter every call site keeps in
`[0, 9]` stays `Unknown` there, and LLVM wraps its handful of iterations in a minimum
trip-count check, a vector body, a reduction and a scalar epilogue.

`trip_count/additive_while.rs` is a subordinate prover of the same fact, for a
counting `while` (`while (c < LIMIT) { …; c = c + STEP }`), not a second
analysis.

`hir_analyses::loops::short_trip` closes that gap after the fact. It is an optional
(`Optimise`) row placed after `nonneg_params`, because `loop_unroll` is mandatory and
may not depend on the optional passes that produce the intervals. It visits `while`
loops only.

- **What the range engine records.** For every `while` whose guard is a pure integer
  comparison, `hir_analyses::range` files `HirProgram::loop_guard_ranges[guard node]`: the
  two operand intervals when the loop is entered (`first_test`), and the two intervals
  of the converged loop head, which cover every test (`every_test`). Writers:
  `range` replaces the table (`set_loop_guard_ranges`), `nonneg_params` extends it
  (`extend_loop_guard_ranges`) with the re-interpretations under a parameter seed,
  which overwrite the entry of the same guard. Not serialised.
- **What qualifies.** `while (i < n)`, `while (i <= n)` and the mirrored `n > i`,
  `n >= i`, where `i` is a bare local that the body advances by a positive literal as
  its last statement, writes nowhere else and never has its address taken, and a body
  with no `break` or `continue` (a `continue` would skip the step). The recogniser
  pieces are `axle_sema_facts::loops::counted`'s. Both the counter's entry interval and
  the limit's must be finite and non-negative, and the counter's next value must fit
  its type. Iteration `k` starts at `i0 + k * step`, so the count is at most
  `floor((limit_hi − start_lo) / step) + 1` for `<=` and
  `ceil((limit_hi − start_lo) / step)` for `<`.
- **What it writes.** First the ceiling itself, `HirTripCount::AtMost(ceiling)` through
  `HirLoopMeta::set_trip_count`, for every loop whose trip count was `Unknown` and whose
  intervals prove one, long or short: the bound is then the one every later reader of
  `trip_count` sees (the loop-continuation branch weights among them), and the journal files it as
  applied. Then `NoVectorize`, through
  `HirLoopMeta::refine_inherited_to_no_vectorize`,
  and only over `Inherit` with `trip_count == Unknown`: a source annotation, an
  unroll boost or an earlier `NoVectorize` stands. The refinement can never loosen a
  directive another rule chose.
- **The threshold.** The comparison is `ceiling <= AUTOVEC_MIN_TRIP_COUNT`, inclusive.
  A ceiling is the *most* iterations the loop can run, so one that can reach the floor
  mostly runs fewer, and at the ceiling the vector body runs once before its epilogue.
  `loop_unroll`'s `too_short_to_vectorize` compares strictly (`<`): it reads the
  stamped `AtMost` bound, and a bound on the floor is not called short since the loop may
  reach the floor. The number is the same constant either way.
- **Which way it errs.** A loop the pass misses keeps the back end's default. A
  ceiling that were too small would switch vectorisation off for a long loop — a lost
  optimisation, never a wrong result.

### When the random-access boost is withheld

A non-affine read earns `Boost(RANDOM_ACCESS_UNROLL_FACTOR)` only if the body also
passes the `body_earns_boost` gate
(`crates/2-sema/axle_sema_passes/src/hir_analyses/loops/loop_unroll/boost_cost.rs`).

| The body holds | Why the boost is refused |
|---|---|
| a loop, at any depth | The inner loop is copied whole and still runs its iterations one after the other, so no chain overlaps. Every level of a nest would take the factor, and the factors multiply: the innermost body is copied `factor` to the power of the depth |
| a call site | A call is a sequencing point the extra copies cannot overlap, and every copy duplicates it. A table built from a libm routine (`t[i] = x.pow(2.4)`) is the typical loss. SIMD vector builtins are inline instructions and do not count |
| more than `RANDOM_ACCESS_BOOST_BODY_COST_MAX` nodes | Cost is the number of statements plus expressions in the body. In a large body the index-then-load chain is a small share of what is copied, so the factor only grows the code. Inlining clones such loops, which multiplies it |

So in a nest the boost lands on the innermost loop alone, the one that holds the
read directly.

Which way "conservative" runs:

- **Withholding** costs memory-level parallelism on a small cache-missing loop that
  holds a call, or runs just over the bound.
- **Granting** costs code size and instruction-cache pressure.
- The bound (`RANDOM_ACCESS_BOOST_BODY_COST_MAX`, `axle_common::limits`) is chosen to sit above
  the histogram loops of `tests/bench/algorithms/nucleotides`, the shape the boost exists for.
- A source `@unroll` or `@vectorize` hint is decided first and ignores both gates.

The boost is held by
[`gather_unroll_boost_ir.rs`](/crates/6-tools/axle_cli/tests/integration/gather_unroll_boost_ir.rs):
a small gather loop keeps `llvm.loop.unroll.count`, a large-body loop has none, and
in a nest exactly the inner loop carries it.

## `loop_arena_scope`

Stamps `meta.arena_per_iteration` on a loop whose body allocates into the arena
without leaking a reference past the iteration boundary.

What codegen then does:

- takes the mark inline, from the arena's thread-local globals (no call to
  `axle_arena_mark`);
- rewinds at every exit of the body: a bare cursor rewind on the common path, a
  call to `axle_arena_reset_to_mark` only when the scope spilled into a new chunk;
- so the peak arena footprint stays bounded by one iteration
  ([`arena.md`](../../../memory/tiers/arena.md)).

The pass visits user functions only. It also stamps `arena_finalizers_per_iteration` in the same breath
(`ScopeStamper::enter_loop`). That flag is implied by `arena_per_iteration` and never
independent of it: a rewind that recycles storage must also run the teardowns
registered in that storage. Codegen takes the two together
(`with_arena_scope(per_iteration, finalizers)`) for the same reason.

**The qualification rule** is `loop_arena_scope::IterationArena::read`. A body
qualifies when both hold:

1. it bumps arena storage at least once — an `ArenaAlloc`, or a `new T[n]` routed
   `ArenaBump` — at any depth, nested loops included, since otherwise the wrap is
   wasted IR;
2. no arena value escapes the iteration. An escape is the value of a `return` or a
   `throw`, an assignment to anything but a local the body declares, an argument at
   a call position that does not lend it (`OwnershipFacts::lends_arg`), a launch
   operand or a coroutine argument, an aggregate, a
   borrow, or a cast.

A `return` or `throw` carrying no arena value leaves through the function's exit
chain, which rewinds below every iteration mark, so it does not disqualify. A
nested loop runs inside one turn, and the outer loop's rewind reclaims whatever it
keeps. Bodies that fail the rule keep `arena_per_iteration = false`; the
function-exit rewind still bounds total memory, just not per iteration.

**One question, two readers.** The descent that reaches the loops is
`walk_iteration_scopes`, which follows statements only. The escape pass runs the
same descent and the same rule before `drop_insertion`, reading every allocation
that may still reach the arena (`ArenaStorage::Placeable`), to decide whether a
`new T[n]` declared in a loop body may be bumped there. That reading refuses every
body the stamped one refuses, so the loop holding such a buffer is a loop this
pass stamps. See
[`../../../memory/tiers/arena.md`](../../../memory/tiers/arena.md#scratch-buffers--new-tn-in-the-arena).

**The journal.** `IterationArena::read` returns the verdict with its evidence, an
`IterationReading` (`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/loop_arena_scope/verdict.rs`):
the first arena allocation and the first escape with its route. The stamp reads the
verdict and the line is filed from the same reading, at the loop's function
(`Subject::IterationRewind`): `ArenaStorageConfinedToIteration` anchored at the
first allocation, or `ArenaValueOutlivesIteration` anchored at the expression the
value left through, its detail naming the route. A loop that bumps nothing files
nothing. `IterationArena::of`, which the escape pass reads, is the same walk with
the evidence dropped.

**An arena value is detected by origin, not by type.** Auto-promotion
(`escape::arena::promote`) rewrites a `HeapAlloc` to an `ArenaAlloc` but keeps the
original `HeapOwned<T>` annotation, so a type-only test is blind to every
auto-promoted value, the dominant case.

A value is arena when:

- it flows from an arena allocation (directly, or through a `Cast`, `Local`,
  `Field`, `Index`, `Deref` or `AddrOf` chain, or a reassigned local); or
- it carries the explicit `HirType::ArenaRef` type.

`ArenaOrigins` solves the body's arena locals as a reachability over its bindings,
on `axle_sema_kernel::dataflow::propagate`. Without the origin gate, a value
smuggled to an outer local would be freed by the per-iteration reset and read on
the next iteration: a use-after-free.

## `unpredictable_branch`

Stamps the condition of every loop-resident `if` whose
`HirIfStmt::select_verdict` is `SelectVerdict::DataDecides` — a select-able
diamond whose choice follows loaded data — so codegen can tag its branch with
LLVM's `!unpredictable`. The row is optional: unrun, no `if` is tagged. The pass
covers every function of the program.

**The accepted shape**, all of it required:

- every statement of the `then` block, and of a plain `else` block when present,
  is `local = value`, with a scalar `value` that is a name, a literal or
  non-trapping arithmetic over them (`HirExpr::is_repeatable_operand`). Both arms
  can then be computed speculatively: neither writes memory, loads, calls or
  traps. At least one such assignment exists, and an `else if` chain is refused;
- the condition is an ordering comparison (`<`, `<=`, `>`, `>=`) of two memory
  reads (an index, a field or a pointee, through any widening), optionally
  behind `&&` / `||` whose left operands are pure comparisons of names. The left
  guard is a bounds clamp such as `r < n`; it keeps the loads on the right in
  range and is not itself data-dependent;
- the condition does not read a local the arms assign. A running minimum
  (`if a[i] < a[best] { best = i }`) reads the local it writes: the branch is
  almost always one way, and a conditional move would add the load's latency to
  every iteration;
- a loop encloses the `if`. The pass tracks loop depth itself, because the node
  cannot see it. Every function starts at depth zero.

**Which way conservative runs.** A refusal costs a branch LLVM might have made a
conditional move. A stamp on a branch that turns out to be well predicted costs a
conditional move where a predicted branch was cheaper: a slower program, never a
wrong one, because the arms are effect-free and the metadata is a hint LLVM may
ignore. Equality tests are refused whatever they compare, since a sentinel or a
miss skews them too often for their shape to say. A comparison against a name
(`a[i] < pivot`) is refused for the same reason: the name is usually the reason
one side wins.

**The journal.** Every `if` that is a diamond (`HirIfStmt::select_verdict` is not
`NotADiamond`) files one `BranchHint` line at its condition: `ChoiceFollowsLoadedData`
when stamped, or the first premise it lacked, in the order the shape is read:
`ConditionNotTwoLoadedValues`, `ConditionFedByItsOwnResult`, then
`BranchOutsideAnyLoop`. The stamp and the line read that one verdict, so they
cannot disagree. An `if` that is not a diamond files nothing. The tests are
`crates/2-sema/axle_sema_passes/src/hir_analyses/loops/unpredictable_branch/journal_tests.rs`.

**Why a branch carries it.** The `if` reaches LLVM as `br` plus a store to the
local's slot. `SimplifyCFG` folds the diamond into a `select` once the slot is a
register, copying `!unpredictable` from the branch onto the `select` it builds,
and the x86 conditional-move converter reads it there: without it, a `select`
whose result feeds the next iteration's address is rebuilt as the branch it was.
Under a `&&` guard the folded branch is the one on the guard's result, which is
the `if`'s own `br`.

The verdict is a program table keyed by the condition's node id, like
`cold_if_arms`, and rebuilt whole on every run. A node re-materialised after the
stamp (a clone with fresh ids) loses its verdict, the conservative direction. It
is not in the stdlib metadata blob, so it needs no schema bump.

## `tail_expr`

Stamps `HirFunction::tail_expr_returns`: `true` when the body ends in an implicit tail
expression (`body.result`) whose value must be routed into a real `ret`. The condition
has three parts:

- the declared `return_type` is non-`Unit`;
- the promoted `effective_return_type` is non-`Unit`;
- the tail itself yields a value. A tail that yields nothing does not qualify.

The third part is not a formality. A block's trailing statement lands in `result`
whatever it is, and a `match` whose arms all return yields nothing. Stamping it `true`
would route the arms' `Unit` into an `i32` return, which is malformed IR.
`HirExpr::is_tail_without_value` answers it, for this pass and for
`return_widening`, which would otherwise wrap the missing value into a `T | null`.

The pass runs after `main_signature`, because it reads `effective_return_type`. A
`void main` is promoted to `i32 main`, but its `return_type` stays `Unit`. So the tail
of `fn main() : void { … }` remains a statement, not a return value.

Codegen's `lower_body` reads the field and chooses the tail-return path or the
fall-through default-return path. It does not re-derive the choice from `body.result`
and the two return types. A `true` stamp over a body with no `result` is a sema/codegen
disagreement and surfaces as a typed internal error, not a panic.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md): the master index of stamps
- [`bounds-and-length.md`](bounds-and-length.md): loop trip-count bounds, consumed by `loop_unroll`
- [`../tail-call-inline.md`](../tail-call-inline.md): `tail_call` and `inline_decision`
- [`../../../codegen/lowering/control-flow.md`](../../../codegen/lowering/control-flow.md): codegen loop lowering

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Random-access detector inside some expression shapes | a read under a `StructInit` field or an allocation-count sub-expression is not seen, so the boost is missed. The detector's walk is conservative, so this under-detects and never over-detects | `hir_analyses::loops::loop_unroll::random_access`, in its expression walk |
