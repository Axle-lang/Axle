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

**On a bounds check the pass only ever writes `Elided`.** It can remove a guard, never put one back, so an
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

The same round writes further facts. Each is absent or conservative unless proven.

| Field | Written by | Proves | Read by |
|---|---|---|---|
| `HirProgram::nonneg_values` | `eval.rs` | the node is `>= 0` within an interval | later sema passes |
| `CallSiteFacts::arg_ranges` | `carry::call_args` | an argument's interval | codegen `expr/args.rs` |
| `DivFacts` operand ranges | `carry::div_operands` | a `/` or `%` operand is `>= 0` | codegen `ops/div_guard.rs` |
| `exactness.fit` (`ArithFit`) | `carry::arith_fit` and its siblings | `+ - *`, compound, `++`, negation stay in the window | codegen arithmetic lowering |
| `narrowing_fit` | `carry::narrowing_fit` | the narrowed value fits the target | codegen `expr/casts.rs`, `expr/narrow_convert.rs` |
| window check of a cast | `window::discharge_proven_window`, window round only | the stored value is inside the slot's window | the cast is lowered plain |
| `HirProgram::loop_guard_ranges` | `loop_guard.rs` | operand intervals of a `while` guard | `loops::short_trip` |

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

The converged interval also feeds the `nonneg_values` table, read by later sema passes, and the claims stamped on nodes that codegen turns into `assume`s and unsigned div/rem: see [`nonneg-values.md`](nonneg-values.md).

### `loop_guard_ranges` → `short_trip`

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
`i < length(arr)` against the **same** array name (`Binding`).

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
| `callees.rs` | `CalleeSummaries`: the published summaries plus the `(class, method)` → `FunctionId` table; `summary_of` / `return_range` resolve a `Call` target through `HirCallTarget::named_function` and refuse any target that does not name one body; `read_by` cuts the table to a body's named callees, so a derivation under it can read nothing else |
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
| `jumps.rs` | where `break` and `continue` send the environment: one jump frame per loop body, joined per target |
| `eval.rs` | the expression evaluator (`eval`) — threads embedded writes, stamps index sites |
| `eval_pure.rs` | the read-only evaluator for range bounds, loop-guard RHS and the stored values of a sealed table (no embedded write); a cell of a sealed table reads its element interval, as in `eval` |
| `collect.rs` | the per-body scans: `collect_poisoned` (address-taken locals, demoted to ⊤), `collect_rewritten_params` (parameters the body writes or whose address it takes, dropped from the seeds), `collect_widen_thresholds` (the ladder, see [widening](#fixpoint-with-threshold-widening)) |
| `carry.rs` | writes a converged interval onto the node that carries it (`Div` / `Mod` operand, call argument, narrowing cast), on the `Stamp` round only |
| `loop_guard.rs` | the operand intervals of a `while` guard, at loop entry and at the converged head, filed through `RangeCtx::mark_loop_guard` |
| `place.rs` | `maybe_elide`: writes `Elided` on an index site whose `HirLenSource` is a constant the interval fits |
| `sealed_tables/` | the element interval of every table only its own name reaches — see [`sealed-tables.md`](sealed-tables.md); held in `RangeCtx::element_ranges` |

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

A jump that leaves a `try` with a `finally` runs its copy of it first. The copy is a statement
ahead of the jump (`LeaveTry`), so the ordinary walk reads it and stamps it like any other.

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
| `Index` | descends into receiver and index, then (in `RangeMode::Stamp`) `maybe_elide`: if the access's `HirLenSource` is `Const(N)` and the index interval `fits_index(N)`, it writes `Elided`. The read's value is ⊤, except for a cell of a [sealed table](sealed-tables.md), whose join over its writers is kept when it fits the type the read is typed at |
| `Call` | descends into the arguments, then reads the callee's [conditional return summary](return-summaries.md). A call stamped as a signed `min` / `max` (`CallEffect::int_extremum`, written where the primitive method is resolved) returns one of its arguments: its value is `Interval::min_with` / `max_with` over theirs and no summary is read, so `x.min(7)` on an unbounded `x` is `(-∞, 7]` |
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

## Tables and callees the interpreter reads

**Two reads reach beyond the local environment.** An `Index` read of a sealed table takes that table's join over its writers, and a `Call` takes the callee's conditional return summary.

- The element interval of a table no other name can write: [`sealed-tables.md`](sealed-tables.md).
- The premise-to-result summary of a function, published for its callers: [`return-summaries.md`](return-summaries.md).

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
   in [sealed tables](sealed-tables.md) makes that a property of the whole body
   rather than of the uses someone thought to forbid: a new way to name the local is an
   unsanctioned occurrence, and a new expression variant must be classified (the match is
   exhaustive).

---

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Runtime-length `T[]` index | not reached by this interpreter ([soundness](#soundness) point 5) | `loop_bounds_hoist`, [`relational`](../relational.md) |

---

## See also

- [interval-domain.md](interval-domain.md) — the lattice, transfer functions, saturation
- [bounds-dom.md](bounds-dom.md) — identical-guard elision (no value proof)
- [div-guard.md](div-guard.md) — signed div/mod guard elision using divisor predicates
- [`../relational.md`](../relational.md) — the relational bounds engine that closes what range cannot
- [`../lowering-stamps.md`](../lowering-stamps.md) — sibling per-node stamps
- [`../../../overview/crate-layout.md`](../../../overview/crate-layout.md) — the kernel
- [`nonneg-values.md`](nonneg-values.md) — the `nonneg_values` table and the node claims this pass fills
- [`sealed-tables.md`](sealed-tables.md) — the element interval of a table only its own name reaches
- [`return-summaries.md`](return-summaries.md) — the premise and result each function publishes for its callers
- [../value-range.md](../value-range.md) — parent index
