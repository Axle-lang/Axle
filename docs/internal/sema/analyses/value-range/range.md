# The range analysis — forward abstract interpreter

**What.** `range` (`hir_analyses/bounds/range/`) is a forward abstract interpreter over the
kernel integer-interval lattice. **Why.** It drops the **array bounds check** of every index
it proves inside `[0, N)` of the constant length stamped on the access. **How.** One
interpretation per function: a dry fixpoint per loop, then one stamping round under the
converged state.

```text
 function body
      │
      ▼
 ┌──────────────────────────┐   collect.rs: poisoned locals, rewritten params,
 │ per-body scans           │   widening ladder
 └────────────┬─────────────┘
              ▼
 ┌──────────────────────────┐   sealed_tables/: element interval of every table
 │ sealed tables            │   only its own name reaches
 └────────────┬─────────────┘
              ▼
 ┌──────────────────────────┐   loop_exec.rs: run_loop, RangeMode::Measure
 │ loop fixpoints (dry)     │   (no stamp, no record)
 └────────────┬─────────────┘
              ▼
 ┌──────────────────────────┐   RangeMode::Stamp, under each converged head
 │ stamping round           │
 └────────────┬─────────────┘
              ├──► `check` = Elided on proven index sites       (place.rs)
              ├──► HirProgram::nonneg_values                    (eval.rs)
              ├──► HirProgram::loop_guard_ranges                (loop_guard.rs)
              └──► DivFacts operands, call arguments, narrowing (carry.rs)
```

---

## What `range` stamps

**The pass only ever writes `Elided`.** It can remove a guard, never put one back, so an
index already proven at lowering (or by the auto-vectoriser, whose vector `Load` / `Store`
builtins are `Elided` by contract) is untouched.

| Stamps onto | Field | Written value |
|---|---|---|
| `HirIndexExpr` (a read `arr[i]`) | `check: BoundsCheckPolicy` | `Elided` (never `Checked`) |
| `HirLValue::Index` (a write `arr[i] = …`) | `check: BoundsCheckPolicy` | `Elided` (never `Checked`) |

Codegen's index lowering (`crates/3-codegen/axle_codegen_lowering/src/mem/index/gep.rs`)
reads `check`:

| `check` | Codegen emits |
|---|---|
| `Checked` | `icmp uge idx, N → axle_panic_oob`, then the GEP |
| `Elided` | the bare `inbounds` GEP, no trap |

The stamping round writes one more field, and only ever tightens it: a `for-of` over
`lo..hi` whose two ends' intervals bound the count (`0..n` with `n : i32<0..6>`, a guard on
`n`) carries `HirTripCount::AtMost(ceiling)` on its `HirLoopMeta::trip_count`
(`counter::stamp_trip_ceiling`; the arithmetic is `axle_interval::trip_ceiling`). An
unclassified loop gets the ceiling, a loop already carrying one keeps the smaller, a literal range
keeps its exact count, and a loop that may run no time stamps nothing — `AtMost` cannot say zero.
It is advisory like the stamp it shares: codegen reads it for the back-edge weight only, and
`loop_unroll` runs before `range`, so the directive does not read it.

`Elided` is *default-safe by omission*. The field is `Checked` unless this pass proves
otherwise, so an un-run `range` pass, or one that fails to converge, keeps every trap.

### One reader, several sources — `nonneg_facts`

**Every "is this value `>= 0`?" goes through one reader.** `hir_analyses/shared/nonneg_facts.rs`
holds what each source proved under its own `SourceTag`; a consumer asks the reader and never
re-decides.

| Source | Premise |
|---|---|
| `index_signedness` | a literal seed no write disturbs, or the window of a bounded slot no write touches |
| `range` (this pass) | a converged interval |
| `relational` | a definition fixpoint over the shared operator table |
| the integer literal | `nonneg_facts::literal_proves_nonneg` |

Left to their own arithmetics the four disagree on the edges, and two consumers picking two
sources would get two answers. With the verdict a lookup, no two sources can drift, and a
fifth prover cannot change an existing consumer's answer by accident.

The literal is deposited too, though `n >= 0` looks impossible to get wrong. What an inline
call site gets wrong is its *surroundings*: whether a widening cast is peeled first. Through
the reader, the peel stays a premise the caller states, and the question has one answer.

### Second output: `nonneg_values` → `assume` + unsigned div/rem

**The converged interval also feeds `HirProgram::nonneg_values: HashMap<HirNodeId, Interval>`**
(rebuilt each compile, not serialised). It carries the **full proven interval**, not a sign
flag: a masked index (`i & 1023`) or a `for`-of induction proves a finite `hi`, not just
`lo >= 0`.

On the stamping round, `eval` records a node at the positions a consumer reads:

| Recorded at | When | Read by | Effect |
|---|---|---|---|
| a `Call` **argument** | its interval is `>= 0` and its type is integer | `expr/args.rs` | `assume(arg >= lo)`, plus `assume(arg <= hi)` when `hi` is finite (not `POS_INF`) |
| a `Div` / `Mod` **divisor** | its own interval is `>= 0` | `positive_range` | the signed guard is dropped when the interval proves `>= 1` |
| a `Div` / `Mod` **dividend** | its own interval is `>= 0` | — | recorded beside the divisor; the unsigned form is chosen from the two operand claims stamped on the node (`DivFacts`), which need *both* |
| an **element count** (`new T[n]`) | its interval is `>= 0` | `array_count_check_downgrade` | the count check is downgraded |
| an **index** (`a[i]`, `a[i] = v`) and a **range bound** (`lo`, `hi` of `lo..hi`) | its interval is `>= 0` | later passes by node id | the fact is on the node; `index_signedness` runs before `range`, so it cannot read it |

Details of the rows:

- **Argument.** The interval is stamped clamped to the argument type's window
  (`ProvenRange::clamped_to`): `[0, 300]` for a `u8` is `[0, 255]`, so the kernel never meets
  a bound its width cannot hold. The `assume`s are compared in the argument type's own
  signedness and width through `FnBuilder::assume_int_in_range`; a `u8` proven `[0, 255]`
  states nothing, since that is the type.
- **Divisor.** The recorded **bounds** are read one pass later: `positive_range` reads the
  divisor entry's interval and drops the signed div/mod UB guard when it proves `>= 1`. The entry
  is filed whenever the divisor is proven, whatever the dividend is: `let d = (k & 7) + 1; x / d`
  loses its guard for an `x` of unknown sign.

**The `assume` is what a dynamic accessor needs.** Once LLVM inlines a body like
`ArrayList.get` (which returns `T | null` and guards `if (index < 0 || index >= len)`):

1. `assume(index >= lo)`, dominating the call, folds the `index < 0` half.
2. A tight enough `assume(index <= hi)` also discharges the `index >= len` half.
3. Either way, the guard, the `T | null` box and the coalescing `select` of a `get(i) ?? d`
   collapse to a bare load.

LLVM cannot recover this on its own: it does not widen a loop-carried LCG, so the
non-negativity of `seed = (seed*k) % M`, and of `seed % size` used as an index, has to be
handed to it. The unsigned div/rem is the value-equivalent shorter form when both operands are
`>= 0`: `seed % 100000` converts, `seed % size64` does not (its divisor is an unproven runtime
`size`).

**Both are default-safe by omission**, like the `Elided` stamp. An empty `nonneg_values` emits
no `assume` and keeps the signed form. The map stores only what was proven: no entry, or
`hi == POS_INF` when only the sign was reached, and codegen never widens a recorded bound.

#### Filter: `assume_utility` — only where a guard reads it

**An argument's `assume`s are withheld when the callee never reads the parameter as a bound.**
`range` records every non-negative integer argument, so `add(list, value)`'s stored element gets
the same two `assume`s as `get(index)`. For a parameter the callee never compares, indexes or
divides with, that is two `icmp`s and two `llvm.assume`s per call with no consumer, reaching
ISel at `-O1` (whose canonicalisation has no `assume` consumer).

`hir_analyses::assume_utility` runs after `nonneg_params` (the last writer of `nonneg_values`)
and narrows each inert argument's own range: its `CallSiteFacts::arg_ranges` entry goes
`Proven` → `ProvenButInert`. Codegen's `announce_arg_range`
(`crates/3-codegen/axle_codegen_lowering/src/expr/args.rs`) announces only `Proven`.

The inert state is a variant of `axle_hir_core::verdict::ProvenRange`, not a second table filtering the first.
A reader holding the node then tells "nothing was proved" from "proved and deliberately not
announced", and the verdict keeps one representation, positional on the call, with no
`HirNodeId` key to collide.

| Module | Question it settles |
|---|---|
| `verdict` | what one body does with its own parameters (copies into locals followed by `ParamAliases`) |
| `tested` | which caller parameter reaches which callee position, saturated with the kernel's `propagate` |
| `filter` | reads the resulting `ParamUses` table at each call and narrows the inert ranges |
| `mod.rs` | the pass entry |

**A local is a copy of a parameter only while nothing writes it.** `let m = n; if (m < 5)`
consumes `n`; `var n = start; while (n > 1) { n = n / 2; }` does not consume `start`. A local
assigned, updated in place or address-taken anywhere in the body is no alias at all (the relation
is flow-insensitive), which errs towards withholding for a copy read before its first write.

**The verdict is three-valued** (`verdict::ParamUse`):

| Verdict | When | `assume` |
|---|---|---|
| `Consumes` | compared against a constant, indexed or divided with, sizing a loop or an allocation — directly or through a callee | kept |
| `Unknown` | a callee with no statically known body, a forwarding edge that could not be recorded, a body with nothing to read | kept |
| `Inert` | only stored, returned or computed over with wrapping arithmetic, and every call it reaches is resolved and inert | withheld |

`Consumes` outranks `Unknown`, which outranks `Inert`: a parameter forwarded to a consumer and
to an unreadable callee is consumed.

**The fact is about the callee's parameter, not the argument's shape.** Two recognisers look
like they answer it and must not be used:

| Recogniser | Why it does not fit |
|---|---|
| `relational::fault::fault_summary` | only summarises a function whose *leading* statement is `if (P) { return null }` / `if (P) { throw … }` |
| `HirAccessor::BoundedRead` | demands the exact `i < 0 || i >= self.<field>` shape |

The sample pinning these `assume`s as load-bearing, `optimize/nonneg_interval_upper_bound.axle`,
calls a function returning `i32` that faults with `return -1`, tests against a literal and
indexes nothing. Neither recogniser sees it. The criterion is the weaker one: the parameter
appears in a comparison, an index or a divisor position, directly or forwarded to a call
position that does.

The forwarding half is a least fixpoint over `(function, parameter)` nodes —
`axle_sema_facts::call::param_index::ParamIndex`, the flattening `ownership::param::store_away`
saturates over, driven by the kernel's `dataflow::propagate` — so each node settles once rather
than the program being re-walked per round.

**Which way conservative runs.** The stamp is *negative*: only a proven-inert argument loses its
announcement. A withheld fact costs a bounds elision and a slower binary, never a failure, and
nothing reports it; an un-run pass reproduces the emit-everything behaviour exactly.

Every unresolved callee keeps its `assume`:

| Callee | Why the `assume` stays |
|---|---|
| indirect, trait-dispatched, builtin | no single body to read |
| constructor | `HirProgram::resolve_call_fid` declines it: `direct_uses` indexes a ctor's parameters against its own body, while an allocation's arguments are shifted by the implicit receiver, so a ctor row would compare argument `i` against parameter `i` and withhold on a misaligned row |
| native | beyond "no body": the `assume` dominates the *caller's* code after the call, where loop-trip reasoning and later guards on the same SSA value read it, so "the callee never reads the parameter" says nothing about those readers. No list of natives, and no `is_native` shortcut, belongs here |

Guard: `optimize/assume_only_where_a_guard_reads_it.axle`,
`optimize/assume_kept_through_a_forwarding_wrapper.axle` and
`optimize/assume_withheld_for_a_copy_that_is_reassigned.axle`, through
`crates/6-tools/axle_cli/tests/integration/assume_utility_ir.rs`. They pin both directions: two
calls differing only in what the callee does with the parameter, the real
`StringBuilder.appendI32` wrapper forwarding to a comparing callee, and a callee whose parameter
only seeds a reassigned local.

Guard: the unit tests in `crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/assume_utility/tests.rs`,
one per `Unknown` path.

### Third output: `loop_guard_ranges` → `short_trip`

**For every `while` whose guard is a pure integer comparison, the operand intervals are filed**
in `HirProgram::loop_guard_ranges: HashMap<HirNodeId, HirLoopGuardRanges>` (rebuilt each compile,
not serialised), keyed by the guard expression.

| Field | Read against |
|---|---|
| `first_test` | the state the loop is entered with |
| `every_test` | the converged loop head, which covers every test of the guard |

The reading is dry (`RangeMode::Measure`) and shape-free: it names no counter and no step.
Whether a guard bounds a trip count is `hir_analyses::loops::short_trip`'s question.

Only the converged stamping round files. A guard interpreted twice in one run (a `try` body
replayed under its catch state) joins its two readings. An absent entry refines nothing.

| Writer | Door | What it files |
|---|---|---|
| `range` | `set_loop_guard_ranges` | replaces the table |
| `nonneg_params` | `extend_loop_guard_ranges` | the parameter-seeded re-interpretations; its entry for a guard supersedes the intraprocedural one, since the seed is the premise every visible call site proves |

### Sibling stamp source: lowering-time length-bound elision

**The same `check` field is also stamped at lowering** by `hir_builder/bounds/`
(`check_index_access`). The two compose because both only ever write `Elided`.

Alongside the constant-interval proof for static arrays, that pass carries a **symbolic length
bound** (`BoundsScope::len_bound`): an index local recorded strictly below `length(place)`,
propagated from `for (i of 0..arr.length)` or an `if/while (i < arr.length)` guard. A
**dynamic** `arr[i]` elides when the scope proves both `0 <= i` (a numeric lower bound) and
`i < length(arr)` against the **same** array place (`PlaceKey`).

| Proof | Reaches a dynamic `T[]` through |
|---|---|
| lowering-time length bound | a symbolically-tracked index binding |
| `bounds_redundancy` | a different offset on the same base |
| [`relational`](../relational.md) | a chain of variable relations |
| `loop_bounds_hoist` | a counted loop over a runtime bound, hoisted once |
| `range` (this interpreter) | none ([soundness](#soundness) point 5) |

Its soundness rests on the reassignment invalidation the numeric range uses, plus two
length-specific kills:

- reassigning the array binding drops every bound against its length;
- any call, constructor or `await` in scope drops **all** length bounds (the callee may
  reallocate the buffer).

Those kills see the body in the order it is lowered, one turn deep. The proof drawn from
`for (i of 0..arr.length)` also needs the header to read `arr.length` again on every turn,
which only holds while the end stays in place. When the body may rebind `arr`, by name or
through its address, `hir_passes::loops::for_of_range_end` binds the end once and, on the
same verdict, puts back the guard of every `arr[i]` that proof elided (a `Lowering` /
`SymbolicLengthGuard` stamp, withdrawn through `HirIndexExpr::withdraw_symbolic_length_proof`).
The rule is on [the range-end page](../../checks/range-and-double-await.md).

See [soundness](#soundness) point 5.

---

## The abstract interpreter

Split across the `range/` submodules:

| Module | Role |
|---|---|
| `mod.rs` | entry `run` and the per-function `RangeCtx` (fields below) |
| `ctx.rs` | `RangeCtx` (the per-function read-only context and its interior-mutable recording channels) and `RangeMode::{Measure, Stamp, Window}`: only a `Stamp` round records verdicts or elides, and only a `Window` round (the mandatory window proof, [`../value-range.md`](../value-range.md#declared-windows--a-premise-and-its-proof)) withdraws a store check of a bounded slot |
| `callees.rs` | `CalleeSummaries`: the published summaries plus the `(class, method)` → `FunctionId` table; `summary_of` / `return_range` resolve a `Call` target through `HirCallTarget::named_function` and refuse any target that does not name one body; `restricted_to` cuts the table to a body's named callees, so a derivation under it can read nothing else |
| `env.rs` | the abstract state `Env = HashMap<LocalId, Interval>` + `env_get` / `env_set` (a write, forgets the expressions over the local) / `env_refine` (a guard's narrowing, keeps them) / `join_env` / `widen_env`; a parameter a guard narrows lives in the same map under `param_slot(id)`, read back through `param_get` as its seed met with the narrowed interval |
| `axle_sema_facts::int::ty_range` | the declared-integer-type value window (`int_type_range`) and the wrap clamp `env_refine` confines every stored interval to (`fit_or_top`) |
| `interp.rs` | the structured statement interpreter (`exec_block` / `exec_stmt`), which hands each loop to `loop_exec.rs` |
| `loop_exec.rs` | the `while` / `do-while` / `for` / `for-of` forms and the widened fixpoint they share (`run_loop`) |
| `narrow.rs` | refines the env by a branch condition: `narrow_true` / `narrow_false` over `Local <cmp> expr` or `Param <cmp> expr` (a parameter the body does not write), `&&` (true edge) and `||` (false edge); a condition that writes is not read (`condition_is_write_free`) |
| `edge.rs` | the environment a branch operand runs in: `edge_env` narrows a copy by one edge of a condition, `eval_logic_operands` evaluates `&&` / `||` with it |
| `expression_facts.rs` | the environment's entries for a sum or difference of two bindings (`x - n`), under synthetic slots: a guard on the expression narrows its slot, the arithmetic transfer reads it back, and a write to either operand clears it |
| `shifted.rs` | reads `local ± offset <cmp> expr` for `narrow.rs`: moves the other side across a bounded offset, and only when the held intervals prove the sum or difference cannot wrap |
| `remainder.rs` | `x - (x / d) * d` over one integer type with `x`, `d` pure leaves reads as `x % d`; `arith_binary` is the arithmetic transfer both evaluators call |
| `try_catch.rs` | the states a `try` statement's handlers and `finally` start from (`exec_try_catch`) |
| `jumps.rs` | where `break` and `continue` send the environment: one jump frame per loop body (and per `try` with a `finally`), joined per target |
| `eval.rs` | the expression evaluator (`eval`) — threads embedded writes, stamps index sites |
| `eval_pure.rs` | the read-only evaluator for range bounds, loop-guard RHS and the stored values of a sealed table (no embedded write); a cell of a sealed table reads its element interval, as in `eval` |
| `collect.rs` | the per-body scans: `collect_poisoned` (address-taken locals, demoted to ⊤), `collect_rewritten_params` (parameters the body writes or whose address it takes, dropped from the seeds), `collect_widen_thresholds` (the ladder, see [widening](#fixpoint-with-threshold-widening)) |
| `carry.rs` | writes a converged interval onto the node that carries it (`Div` / `Mod` operand, call argument, narrowing cast), on the `Stamp` round only |
| `loop_guard.rs` | the operand intervals of a `while` guard, at loop entry and at the converged head, filed through `RangeCtx::mark_loop_guard` |
| `place.rs` | `maybe_elide`: writes `Elided` on an index site whose `HirLenSource` is a constant the interval fits |
| `sealed_tables/` | the element interval of every table only its own name reaches — see [below](#element-intervals-of-sealed-tables); held in `RangeCtx::element_ranges` |

What `RangeCtx` (`mod.rs`) holds per function:

| Field | Holds |
|---|---|
| poison set, buffer counts, local type-ranges | the inputs of the scans above |
| widening thresholds | the ladder of [widening](#fixpoint-with-threshold-widening) |
| `param_ranges` | the parameter seeds: a bounded parameter's declared window on every pass, and the interprocedural `nonneg_params` re-run's join of the call-site arguments; absent otherwise, where a `Param` read is ⊤ |
| `rewritten_params` | the parameters the body writes or takes the address of: they read their seed alone and no guard narrows them |
| `declared_windows` | the window of each local whose type declares one, met with on every read of it |
| `callees` | the conditional return summaries a `Call` reads, with the method table resolving a call to the function a summary is keyed by; the premise is checked against the site's own argument intervals |
| `nonneg` | the recording map drained into `HirProgram::nonneg_values` |
| `ret_ranges` | every `return` value's interval, **unfiltered**: what the summary producer narrows a premise candidate against |

**`nonneg_params` is the interprocedural tier, built on this interpreter.**
`hir_analyses/arithmetic/nonneg_params/` takes a free function whose every reference is a direct
call it can enumerate, seeds `param_ranges` with the join of the callers' proven argument
intervals, and re-runs the same interpretation over the callee body. Its visibility proof, the
conditions under which "every caller is visible" holds, is in
[`../lowering-stamps.md`](../lowering-stamps.md).

### The environment (`env.rs`)

**`Env` is a canonical map `LocalId → Interval`: an absent key means ⊤.** ⊤-valued keys are
never stored, so map equality is a sound fixpoint test and the state stays bounded. A local that
is absent or poisoned reads as ⊤, can never be proven in bounds, and its index stays `Checked`.

| Operation | Rule |
|---|---|
| `join_env` | keeps only the **intersection** of keys: a key on one side is ⊤ on the other, so its join is ⊤ and it is dropped |
| `env_refine` | stores an interval, confined first to the local's **declared integer width** (the store clamp, see [soundness](#soundness)); a guard narrowing a local uses it, since that says nothing new about the value and an expression slot built on it stays true |
| `env_set` | a write: `env_refine`, then clears every expression slot that depends on the local, since a store changes the value those entries were about |

### Forward interpretation (`interp.rs`, `loop_exec.rs`)

**`exec_block` threads `env` left to right** through the statements and the trailing block
expression. `exec_stmt` handles the whole `HirStmtKind` surface structurally:

| Statement | Interpretation |
|---|---|
| straight-line code | threads the env through |
| `if` | both arms from a cloned entry env, narrowed by the condition on the taken arm and by its negation on the other when the condition stores nothing (`narrow.rs`); the exits of the arms that fall through `join_env` at the merge, and an arm that leaves the statement (`return`, `throw`, `break`, `continue`: `HirBlock::leaves_join`) is dropped from it (`merge_branches`), so `if (x < 0 \|\| x >= 28) { return 0; }` leaves `x` inside `[0, 27]` for what follows |
| `while` / `do-while` / `for` / `for-of` | a fixpoint (`run_loop`), then the body stamped once under the converged loop-head invariant |
| `break` / `continue` | the env joined into the innermost loop body's jump frame (see [jumps](#where-a-jump-lands)) |
| `try/catch` | each handler starts from the pre-try env **minus every local the try block writes** (a throw can leave the block at any point), then joins; a `finally` is stamped under the fall-through state joined with the pre-try env minus everything the try block *and* the handlers write — the state covering an uncaught throw, a `return` and a loop jump |
| `match` / ternary / null-coalesce | the env cloned per branch, then joined; a ternary's two arms are narrowed by the condition and its negation, as an `if`'s are |
| compiler-inserted releases (`Free`, `DropArray`, `ReclaimSlot`, …) | no tracked write: the env passes through; the arm is exhaustive, so a new `HirStmtKind` breaks the build (CONV-003) |

The narrowed `if` is what carries `m = v - (v / 17) * 17; if (m < 0) { m += 17; }` to `[0, 16]`:
the remainder is `[-16, 16]`, the correction runs on `[-16, -1]` and lands on `[1, 16]`, the
fall-through holds `[0, 16]`. The negation is taken over integer comparisons only, since a float
`NaN` makes both a comparison and its negation false.

### Where a jump lands

**A jump is the one statement whose state does not go to the next statement.** `continue`
reaches the loop's next step and `break` the statement after the loop. `jumps.rs` gives each loop
body a frame; `break` and `continue` join the env into the innermost one, and the loop takes it
back:

| Jump | Joined into | Before |
|---|---|---|
| `continue` in `while` / `for-of` | the state that reaches the loop head | — |
| `continue` in a C-style `for` | the state the update runs on | the update |
| `continue` in `do-while` | the state the guard is evaluated on | the guard |
| `break` | the post-loop state (`run_loop`, with the entry and the body exit) | — |

The three `continue` rows are one mechanism: `exec_loop_body` returns the body's fall-through
joined with every `continue` as `next_step`, and `loop_exec.rs` evaluates the update (`for`) or the
guard (`do-while`) on that state.

A `try` with a `finally` opens a frame of its own. A jump that leaves it runs the `finally`
first, so the frame's jumps are replayed through the `finally` body (unstamped) and only then
handed to the enclosing loop's frame.

The env still flows past the jump to the next statement, which cannot be reached from it: a wider
state there, never a wrong one. The frames close the other direction. Left on the fall-through
path, a `continue` never reaches the loop head, a local it carries past a later assignment keeps
that assignment's value, and the fixpoint converges on an interval the program leaves — which
reaches codegen as an `assume` every LLVM level may fold the callee against.

Guard: `optimize/range_jump_states_reach_their_target.axle`, one function per row of the table
plus the `catch` and `finally` entries; `opt_floor_equivalence` sees each of them differ between
`-O0` and `-O2` without the frames.

### Expression evaluation (`eval.rs`)

**`eval(ctx, env, expr, mode)` computes an expression's `Interval` while threading the env
through every embedded write.** Axle assignments, `++` and compound ops are expressions, so an
`arr[d += C]` must see the post-increment value.

| Expression | Interval |
|---|---|
| `IntLiteral(n)` | `[n, n]` |
| `Local(id)` | `env_get` (⊤ if poisoned or absent) |
| `Field` of a bounded slot | the window the field declares (`RangeCtx::field_read`), when the read's own type holds it; ⊤ for a field with no window and for the null-safe `?.` form |
| `r.start` / `r.end` of a range local | the interval of the `lo` / `hi` the local was initialised from (`held_range`), when the body neither reassigns nor takes the address of `r` and both ends are plain reads; the environment carries them under a synthetic key per end. The `r.inclusive` flag is no bound |
| `+ − × << unary‑` | the interval transfer, then **`fit_or_top`**: the math interval is a value bound only when it wholly fits the result type (no wrap possible), otherwise ⊤ |
| `x % C` (literal `C`) | `rem_const` |
| `x & maskLit` | `and_mask` |
| `Cast` | `int_cast` of `axle_sema_facts::int::transfers`, shared with `eval_pure` (rule below); `eval` also stamps the `narrowing_fit` witness on `IntTruncation`, the verdict being the kernel's `value_verdict` over the target's window (`carry::narrowing_fit`); `T::from` / `T::clamp` carry the same witness, stamped at lowering from the same verdict (`CastKind::is_range_tested` names the kinds a fit can drop the test of) |
| `Index` | descends into receiver and index, then (in `RangeMode::Stamp`) `maybe_elide`: if the access's `HirLenSource` is `Const(N)` and the index interval `fits_index(N)`, it writes `Elided`. The read's value is ⊤, except for a cell of a [sealed table](#element-intervals-of-sealed-tables), whose join over its writers is kept when it fits the type the read is typed at |
| `Call` | descends into the arguments, then reads the callee's [conditional return summary](#conditional-return-summaries). A call stamped as a signed `min` / `max` (`CallEffect::int_extremum`, written where the primitive method is resolved) returns one of its arguments: its value is `Interval::min_with` / `max_with` over theirs and no summary is read, so `x.min(7)` on an unbounded `x` is `(-∞, 7]` |
| containers (`*Alloc`, `StructInit`, …) | descend to reach nested index sites; ⊤ as their own value |

**The cast rule reads the two integer kinds, not the cast kind's name**, through
`Interval::converted`:

| Operand against the target | Interval after the cast |
|---|---|
| every value fits the target | kept as is: `(x & 15u32) as i32` stays `[0, 15]`, a same-width reinterpret included |
| a signed operand reaching below zero, cast to an unsigned type | **not** kept: sign extension puts its negatives at the top of the target window |
| does not fit, the cast wraps, the operand within one lap of the target's modulus | the exact wrapped image |
| does not fit, the cast wraps, spanning two laps | the target's window |
| does not fit, `CheckedIntNarrowing` | the meet with the window (the other values trap) |
| any non-integer cast | ⊤ — an exhaustive `match` on `CastKind` |

`eval_pure` is the read-only twin for `for-of` range bounds and the RHS of a loop guard, where no
store is expected. It is best-effort: any shape it does not model yields ⊤, and its saturating
arithmetic only over-approximates, so a bound it returns is never tighter than reality.

### Loop-guard narrowing (`narrow_true`)

**Where the guard dominates the body, the body env is refined under "condition is true".** That
is a `while` / `for` head, never a `do-while` tail: `while (j < N)` lets the body see `j <= N-1`.

A comparison tightens a range when one side is a local, or a parameter the body never writes,
and the other side is an expression (the mirror `N > j` too). `&&` narrows on its true edge and
`||` on its false edge, via `Interval::meet`. Every other condition leaves the env unchanged,
which only keeps a wider, still valid range.

**A local shifted by a bounded offset narrows too.** `x - n >= 0`, `x + 3 <= 127` and their
mirrors move the other side across the offset (`bound ± offset`, `bounds/range/shifted.rs`) and
narrow `x` by the result.

Axle integers wrap, so the shift is taken only when the held intervals prove the exact
`x ± offset` stays inside its type. `x - 1 >= 0` over a full-width `x` is true for `i32::MIN`
(it wraps to `i32::MAX`) and narrows nothing, and an unbounded offset fails the same test.

**A guard on a sum or difference of two ranges narrows the expression.** `x - n >= 0` with `n`
itself a range is a relation between two variables, and narrowing `x` alone leaves `x - n` wide.
`expression_facts.rs` gives each such expression a synthetic slot in the environment, narrowed by
the guard like a local and met into the arithmetic transfer wherever the same expression is
evaluated, so a call argument `x - n` is proven non-negative.

A slot is forgotten with every write to either operand, through `env_set`, the one door a write
goes through (a `try` block's writes, a loop's exit and a plain store included). It is never
created for a poisoned local, a parameter the body writes, or an operand of another width. A
guard's own narrowing goes through `env_refine`, because refining an operand is not a write.

**The right operand of `&&` / `||` is evaluated on the edge where it runs.** `a && b` runs `b`
only when `a` held, and `a || b` only when it did not, so `b` sees the guard of `a`: a call
written inside a guard chain (`x - n >= 0 && f(x - n)`) has its argument proven like one in the
guarded body (`edge.rs`).

A left operand that writes narrows nothing. The environment after the pair is the join of the
path that stopped after `a` and the one that ran both. A ternary's two arms use the same door.

**The constraint is also met with the local's type window.** A local holds a value of its type,
so an unbounded `n` under `n > 1` is `[2, MAX]`. After a loop's join the held state can be wider
than the type: met with the guard alone it gives `[2, +∞)`, which `env_refine` cannot store
inside the width and records as ⊤. The guard would narrow nothing, and the Collatz `n % 2` under
`while (n > 1)` would stay signed.

Guard: `crates/2-sema/axle_sema/tests/pipeline/guard_narrowing.rs`.

### `for-of` induction seeding

**A `for v of lo..hi` seeds `v` each round, only when the body never writes `v`.** The seed is
`[lo, hi-1]` (exclusive) or `[lo, hi]` (inclusive); a body reassignment would break the
loop-control range assumption. It mirrors the demotion in
[`../lowering-stamps.md`](../lowering-stamps.md#master-table-of-stamps), and it is the common
`for i of 0..arr.len { arr[i] }` elision.

---

## Element intervals of sealed tables

**`count[table[i]]` is in bounds when every cell of `table` is below `count.length`.** For a
local `table` whose only writer is `table[i] = (x >> 30) & 3`, that is a fact about the
**program**, not about any loop: each cell holds what the initializer put there or one of the
stored values, so their join bounds any read of any cell, whatever order the stores run in.
`sealed_tables` computes that join once per function, before the interpretation starts, and the
`Index` read transfer returns it.

### Sealed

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

### The element interval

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

### A table that reads itself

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

### Window and direction

**One writer, read-only after.** `sealed_tables::element_ranges` is called from the one place a
`RangeCtx` is built (`interpret_function`), so the interprocedural re-run recomputes it under its
own parameter seeds. The result is complete before the first expression is evaluated.

It is not a stamp on the HIR: nothing downstream reads it, and the facts it enables reach codegen
as the existing `Elided` policy and `nonneg_values` entries.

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

## Conditional return summaries

**`super::return_summary` publishes, per function, `HirReturnBound { premise, result }`**: what
the return value is proven to be **given** an interval its integer parameters stay within.
`eval`'s `Call` arm checks the premise against the intervals that site proved; one integer
argument outside it and the result is ⊤.

The result is also confined to the call's own integer type: an interval the type could not hold
would wrap on the way out, so it reads ⊤.

**Why conditional.** An unconditional interval for a mixer is ⊤ and says nothing.
`(s * 48271) % M` is non-negative only when `s` is (a signed `%` takes the dividend's sign), and
the product fits only when `s` has a ceiling. The premise carries both halves: the callee assumes
it, the caller proves it.

**What it unblocks is a cycle.** `s = mix(s, …)` in a caller's loop feeds the argument from the
callee's own return. With the `Call` read as ⊤, the local is unbounded from the second iteration
on, the join over the callee's call sites is never complete, and its parameter is seeded at no
number of tours.

### The join covers both return carriers

**A function returns through `HirStmtKind::Return(Some(e))` and through the body's tail in
`HirBlock::result`.** Lowering puts any trailing expression statement in the tail, because the
AST carries no "had a semicolon" flag. The tail is not a `HirStmt`, so a statement walk never
reaches it.

A producer walking statements joins over a **proper subset** of the returns while believing it
has them all. That is a false summary, not a weak one: `if (x < 0) { return 0; }` followed by a
tail `x + 3` publishes `[0, 0]`, and a caller indexing with the result drops a bounds check on an
out-of-bounds access.

So the set comes from `axle_hir::query::return_sites`, which both the recorder
(`interp::exec_function_body`) and the consumer ask, and a `debug_assert` in `interpret_function`
holds the two to the same list.

Guard: `return_summary_tail_ir` over `return_summary_tail_{covered,unproven}.axle`, whose halves
fail in opposite directions without it.

### Methods

**A class method is summarised like a free function** — a summary is keyed by the `FunctionId`
that runs — and read through the `(class, method)` slot a `Method` call names (`CalleeSummaries`,
built from `HirProgram::method_functions` because the interpreter holds the bodies mutably). It
is sound for three reasons:

| Reason | Why |
|---|---|
| dispatch on a class is static ([`../../typing/type-narrowing.md`](../../typing/type-narrowing.md)) | a slot is one body whatever the receiver's runtime class, and no override runs in its place; `(class, method)` is one `FunctionId` after monomorphisation, and a template body (`type_params`, `is_template_body`) is never summarised |
| a `TraitMethod` or `Indirect` callee selects its body at run time | `named_function` answers `None` and the call reads ⊤ |
| the receiver is no integer parameter | it takes part in neither the premise nor the derivation; a field it holds reads ⊤ in the body, so a result depending on one is not bounded and not published |

### Which summary is published

**An unconditional summary beats a conditional one, on containment only.** When the body proves a
result under premise ⊤ and that result lies inside what the modulus ladder proved, the summary is
published with premise ⊤. A `wrap` folding any integer into `[0, C-1]` has to answer for the
negative argument its caller holds, which the `[0, +inf)` premise of the ladder refuses.

The containment condition matters: a mixer `(s * a) % M` is `[0, M-1]` for a non-negative seed and
`[-(M-1), M-1]` for any, and replacing the first by the second would lose the sign a caller's
loop carries across its back edge.

**A parameter the body writes is not seeded.** A seed describes the parameter on entry, a `Param`
read answers it for the whole body, and the interpreter tracks writes of locals only. Source
code never re-binds a parameter (E0004): a body evolving one copies it, `var left = v;`, and the copy
is a local the interpreter tracks through every write. A pass may still write a parameter in the
HIR, so `collect_rewritten_params` drops every parameter the body assigns, updates or takes the
address of — in `interpret_function`, so the premise probe, the interprocedural seed and the
intraprocedural pass share it.

Guard: `optimize/param_copy_rewritten_return_keeps_trap.axle` (a copy stepped past the range the
caller proved) against
`param_read_only_return_needs_no_trap.axle`, and `remainder_method_index_needs_no_trap.axle`
against `remainder_method_unbounded_index_keeps_trap.axle`, through
`crates/6-tools/axle_cli/tests/integration/return_summary_ir.rs`.

Guard: the sema-level halves (same-named methods of two classes, recursion, the conditional
mixer) in `crates/2-sema/axle_sema/tests/pipeline/method_return_summary.rs`.

**The first summary.** `nonneg_params`' tour derives a summary even when it has no seed to apply
and no summary to consume; otherwise a program whose only interprocedural fact is a return bound
would never publish one.

**The premise candidates come from the body's own modulus ladder** — the rungs the widening
section uses — largest first, capped, with `[0, +inf)` last for a body with no modulus. Nothing
is published until the body **reproduces** the premise (`result ⊑ premise`): that
assume-guarantee step lets a caller's own loop fixpoint carry the bound across an iteration.
Recursion needs no special case: a callee with no summary yet reads ⊤, a cycle's return join is
therefore ⊤, and ⊤ is never published.

### Derived again only when a callee moved

**A summary depends on the body and on the summaries of the functions it calls by name, and on
nothing else.** `ReturnSummaries` derives each function under a `CalleeSummaries` restricted to
those callees (`hir_analyses/shared/callee_lists.rs` names them, once per run) and remembers the
table it derived from. A later tour finding every named callee's summary unchanged skips the
function, since the answer would be the same.

Two facts hold this:

- the derivation interprets a throwaway clone of the body;
- the `Elided` stamps the re-interpretation of the real body writes are never read back for an
  interval.

A missed invalidation would cost precision, never soundness: each published summary is a true
premise-to-result claim on its own, and a looser one is not a false one.

---

## Fixpoint with threshold widening

**`run_loop` solves each loop to a fixpoint, then stamps its body once under the converged
loop-head invariant.** That invariant over-approximates every iteration's state, which is what
makes an elision *inside* a loop sound.

```text
head ← entry (+ induction seed)
repeat up to WIDEN_ROUND_LIMIT (32):
    body_exit ← transfer(head)            # one dry iteration (RangeMode::Measure)
    cand      ← join_env(head, body_exit) # (+ re-seed induction)
    widened   ← widen_env(head, cand)     # the termination lever
    if widened == head: converged; break
    head ← widened
stamp_head ← converged ? head : ⊤ (empty env)   # cap exhaustion ⇒ no elision
transfer(stamp_head, RangeMode::Stamp)          # the real stamping pass
```

**Plain widening is too blunt.** `Interval::widen` pushes any outward-moving endpoint straight to
∓∞, so the ascending chain stabilises in one step, and a bound a **modulus or mask re-establishes
every iteration** is thrown away.

**Threshold widening (`Interval::widen_thresholds`) snaps an outward-moving endpoint to the
tightest threshold still covering it**, instead of ∓∞. The per-function `widen_thresholds`
ladder is collected once in `collect_widen_thresholds`:

| Found in the body | Rungs added |
|---|---|
| `x % C` | `C-1` and `-(C-1)` |
| `x & mask` | `mask` |
| a call to a function with a conditional return summary (`super::return_summary`) | that summary's premise and result endpoints |

The last rung spans a **caller/callee** pair. The modulus confining a value often lives in the
callee while the loop carrying it lives in the caller, which may have no modulus of its own:
`drive`'s `s = mix(s, …)` enters the loop inside `mix`'s premise and returns inside it. Without a
rung there, widening sends `s` to ∓∞ on the first back edge, the next round's argument fails the
premise, and the fact is lost for good.

For the classic LCG:

```text
seed = 12345;
while (true) {
    seed = (seed * 1103515245) % 2147483647;   // pinned to [0, M-1] each iter
    x = arr[seed % 20000];                      // ∈ [0, 19999] ⊂ [0, 20000)
}
```

the `hi = M-1` rung stops `seed`'s widening at `2147483646` rather than `+∞`, keeping `seed`
non-negative; `seed % 20000` then fits `[0, 20000)` and the check is elided. On top of the ladder,
`widen_env` clamps the widened result back up to `[0, +∞)` **when the post-join value is
non-negative**, preserving the `lo = 0` of a non-negative induction.

Both refinements stay **sound** (the result ⊒ both inputs) and **terminating**: each endpoint
climbs a finite ladder `{concrete} ∪ thresholds ∪ {∓∞}` monotonically. `WIDEN_ROUND_LIMIT` (in
`loop_exec.rs`) caps the rounds; exhausting it falls back to the ⊤ stamping head, so every index
stays `Checked` — sound, just unoptimised.

---

## Soundness

**A wrongly elided bounds check is a memory-safety hole** (an out-of-bounds read or write with the
trap removed), so the analysis is conservative by construction. Six guarantees carry it:

1. **⊤ is the default everywhere.** An unmodelled expression, an untracked or poisoned local, or a
   loop that fails to converge yields ⊤, which never `fits_index` any length. The pass writes
   `Elided` only on a positive proof, `Checked` never.

2. **Two's-complement wrap clamp (`fit_or_top`).** Axle integer `+ − × << unary‑` **wrap** (codegen
   emits `add` / `mul` with no `nsw`), so a math interval that overflows the result type bounds
   nothing: the wrapped value can land anywhere, negatives included. `fit_or_top` keeps the
   interval only when it wholly fits the type. This is why the `i64` LCG elides and the same LCG
   at `i32` does not: `seed * 1103515245` overflows `i32` at once, the interval is ⊤, the modulo is
   symmetric, and the index is not provably non-negative.

3. **Store-side width clamp (`env_refine`).** The twin of `fit_or_top` on the store path: an interval
   written to a local is first confined to the local's declared integer width. An accumulator
   widened to `[1, +∞)` and stored in an `i32` wraps and can be negative, so it collapses to ⊤;
   that is what makes a later `x % C` / `x & mask` on a *stored* local sound. `local_ranges` is
   built from each `HirLocal`'s declared type via `int_type_range`.

4. **Address-of poisoning.** A local whose address is taken (`&local`) opens a store channel this
   value-blind pass cannot follow, so it is ⊤ for the whole function (`PoisonCollector`,
   mirroring `div_guard` / `index_signedness`). `env_get` masks even a stored value for a poisoned
   local.

5. **Length read off the stamp, not re-derived.** The `N` proven against is the access's own
   [`HirLenSource::Const(n)`](../lowering-stamps/bounds-and-length.md), the field codegen
   dispatches its guard on, so proving `idx < N` bounds the very allocation the `inbounds` GEP is
   built against (CONV-001). Reconstructing it from `receiver.ty` plus a locals lookup would be a
   second opinion beside the stamp, and would stop at what the *type* says — nothing for a
   field-rooted receiver, even after `field_len` folded its count.

   A `Header` length is a runtime value this interpreter has no numeral for, and an `Unknown` one
   is no length at all: both stay `Checked`. This interpreter never elides a runtime-length `T[]`.
   The [lowering-time length bound](#sibling-stamp-source-lowering-time-length-bound-elision),
   [`relational`](../relational.md) and `loop_bounds_hoist` each reach their own shapes, all
   proving `i < length(arr)` against the array's runtime header rather than a compile-time `N`.

6. **A cell interval is claimed only for a table no one else can write.** The `Index` read
   returns a join over writers, sound exactly when those are all the writers there are. The tally
   in [sealed tables](#element-intervals-of-sealed-tables) makes that a property of the whole body
   rather than of the uses someone thought to forbid: a new way to name the local is an
   unsanctioned occurrence, and a new expression variant must be classified (the match is
   exhaustive).

---

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Runtime-length `T[]` index | not reached by this interpreter ([soundness](#soundness) point 5) | `loop_bounds_hoist`, [`relational`](../relational.md) |
| Callee with no statically known body | verdict `Unknown`: its `assume` is kept, so no elision is gained | `arithmetic/assume_utility/verdict.rs` `direct_uses` |
| Table with an unsanctioned use | unsealed, so every read is ⊤ | `bounds/range/sealed_tables/mod.rs` sanctioned positions |

---

## See also

- [interval-domain.md](interval-domain.md) — the lattice, transfer functions, saturation
- [bounds-dom.md](bounds-dom.md) — identical-guard elision (no value proof)
- [div-guard.md](div-guard.md) — signed div/mod guard elision using divisor predicates
- [`../relational.md`](../relational.md) — the relational bounds engine that closes what range cannot
- [`../lowering-stamps.md`](../lowering-stamps.md) — sibling per-node stamps
- [`../../../overview/crate-layout.md`](../../../overview/crate-layout.md) — the kernel
- [../value-range.md](../value-range.md) — parent index
