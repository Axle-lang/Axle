# Value-range analysis — bounds-check & div-guard elision

Two read-only guard-elision analyses that share one idea: a **runtime
safety guard is dead when sema can prove the fact it checks**. Both stamp
that proof on the HIR and let codegen drop the guard — *sema decides,
codegen transcribes* (CONV-001). Neither ever asks codegen to re-derive
anything; codegen reads a field and either emits the guard or does not.

- **`range`** (`hir_analyses/range/`) — a forward abstract interpreter
  over an integer-interval lattice that elides the **array bounds check**
  on every index proven within `[0, N)` of a static-length receiver.
- **`div_guard`** (`hir_analyses/div_guard.rs`) — a one-shot syntactic
  scan that elides the **signed `div`/`mod` UB guard** on a divisor
  proven `>= 1`.
- **`bounds_dom`** (`hir_analyses/bounds_dom/`) — elides the bounds check
  of an `arr[i]` whose *textually identical* guard already ran on every
  path that reaches it (see
  [§bounds_dom](#sibling-identical-guard-elision-bounds_dom)). It proves
  nothing about the index's value; it proves the guard is a repeat.
- **`loop_bounds_hoist`** (`hir_analyses/loop_bounds_hoist/`) — replaces a
  counted loop's **per-iteration** bounds guard with ONE preheader precheck
  `n <= arr.length`, then elides the in-body guards. Covers both
  `for (i of L..n) { arr[i] }` and the counted `while`
  (`i = L; while (i < n) { …; i = i + step }`, the dominant stdlib shape).
  Where `range` proves an index in bounds at compile time, this pass proves
  it *loop-invariant*: a runtime bound `n` unrelated to `arr.length` cannot
  be folded away, but `n <= length` checked once covers every `i < n`. It
  is the one path that elides a **runtime-length `T[]`** under a runtime
  bound. Sound only when: `i >= 0` (literal-`>= 0` init/range start) and `i`
  moves up by a positive-literal step exactly once as the loop's last act;
  the bound is loop-invariant (a body that reassigns it re-guards); the body
  is call-free (pure builtins exempt); and the array is never reassigned /
  address-taken / shared / body-declared. Runs **after** `template_body` and
  skips native + `is_template_body` bodies: a generic template is carried as
  its class's `generic_body` and the loop-node precheck does not survive the
  per-instance clone, so hoisting the template would leave each instance
  elided-with-no-trap; the concrete **instance** (`carried_body`) is hoisted
  here instead, its precheck emitted straight to codegen. See the module
  doc's soundness section, and `loops/precheck.rs` for the shared preheader
  emission.

- **`positive_range`** (`hir_analyses/positive_range.rs`) — the
  variable-divisor half of `div_guard`, decided from `range`'s converged
  interval rather than from surface arithmetic (see
  [§positive_range](#positive_range--the-sound-recovery-of-the-variable-divisor-case)).

They are scheduled in the order `… index_signedness → scalar_signedness →
div_guard → range → bounds_dom → bounds_redundancy …`, with `positive_range`
following the relational tier and `loop_bounds_hoist` later still; see
[`lowering-stamps.md`](lowering-stamps.md) for the full table. `div_guard`
runs before `range` because `range` is what fills the intervals
`positive_range` then reads to recover the variable divisors `div_guard`
refused.

> Every stamp on this page is optimisation-only — an un-run pass leaves
> every guard in place, which is correct, just unoptimised (see
> [§Soundness](#soundness-the-only-thing-that-matters)).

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

Three analyses answer "is this value `>= 0`?", each in its own arithmetic:
`index_signedness` from a literal seed no write disturbs, this pass from a
converged interval, and `relational` from a difference fixpoint. They do not
agree on the cases their arithmetics differ on, and a consumer that picks one
gets a different answer from a consumer that picks another.

`hir_analyses::nonneg_facts` makes that structural: every source **deposits**
what it proved, and every consumer asks `axle_sema_kernel::bounds` instead of
re-deciding. The verdict becomes a lookup, so two sources cannot drift on the
edges — and adding a fourth prover cannot change an existing consumer's answer
by accident.

### Second output: `nonneg_values` → `assume` + unsigned div/rem

The same converged interval also feeds a program-level side table,
`HirProgram::nonneg_values: HashMap<HirNodeId, Interval>` (a twin of
`div_guard_safe`, rebuilt each compile, not serialised). Unlike a plain
sign flag, the map carries the **full proven interval** — a masked index
(`i & 1023`) or a `for`-of induction variable proves a tight finite `hi`,
not just `lo >= 0`. On the stamping pass, `eval` inserts a node-id at
exactly the two positions codegen reads:

| Recorded at | When | Codegen reads it in | Effect |
|---|---|---|---|
| a `Call` **argument** | its interval is `>= 0` and its type is integer | `expr/args.rs` | emits `assume(arg >= lo)`, plus `assume(arg <= hi)` when `hi` is finite (not `POS_INF`) |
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
consumer, and at `-O0` (`always-inline,mem2reg,sroa,simplifycfg`) they
reach ISel.

`hir_analyses::assume_utility` runs after `nonneg_params` (the last writer
of `nonneg_values`) and stamps `HirProgram::assume_suppressed`, the
argument nodes whose fact is inert. Codegen's `assume_nonneg_if_stamped`
skips those and reads nothing else.

**The fact is about the callee's parameter, not the argument's shape.**
Two existing recognisers look like they answer this and must not be used
for it: `relational::fault_summary` only summarises a function whose
*leading* statement is `if (P) { return null }` / `if (P) { throw … }`,
and `HirAccessor::BoundedRead` additionally demands the exact
`i < 0 || i >= self.<field>` shape. The sample that pins these `assume`s
as load-bearing — `optimize/nonneg_interval_upper_bound.axle` — calls a
function returning `i32` that faults with `return -1`, tests against a
literal, and indexes nothing. Neither recogniser sees it, so keying on
either would delete a fact that demonstrably folds a guard. The criterion
is the weaker one: the parameter appears in a comparison, an index, or a
divisor position — directly, or forwarded to a call position that does
(a fixpoint, because the property composes through a wrapper).

**Which way conservative runs.** The stamp is a *negative* set, and that
is deliberate. A withheld fact costs a real bounds elision and shows up as
a slower binary, never as a failure — nothing downstream reports it. So an
empty set reproduces the emit-everything behaviour exactly, and every
unresolved callee keeps its `assume`: indirect, trait-dispatched, builtin,
constructor, or native with no body to read.

Measured over the 41 `tests/bench` programs: **97 → 67** `llvm.assume`
calls in the raw module, with the `-O3` `axle_panic_oob` count unchanged
at **137** overall and per file — the check that no real elision was lost.
Guarded by `optimize/assume_only_where_a_guard_reads_it.axle` plus
`crates/6-tools/axle_cli/tests/integration/assume_utility_ir.rs`, which
pins both directions on two calls that differ only in what the callee does
with the parameter.

### Sibling stamp source: lowering-time length-bound elision

The same `check` field is also stamped **at lowering** by
`hir_builder/bounds/` (`check_index_access`), the two sources composing
because both only ever write `Elided`. Alongside the constant-interval
proof for static arrays, that pass carries a **symbolic length bound**
(`BoundsScope::len_bound`): an index local recorded strictly below
`length(place)` — propagated from `for (i of 0..arr.length)` or an
`if/while (i < arr.length)` guard. A **dynamic** `arr[i]` elides when the
scope proves both `0 <= i` (a numeric lower bound) *and* `i <
length(arr)` against the **same** array place (`LenKey`). This is the one
path that elides a dynamic `T[]` — the `range` interpreter below never
does (guarantee 5). Its soundness rests on the same reassignment
invalidation the numeric range uses, plus two length-specific kills:
reassigning the array binding drops every bound against its length, and
any call / constructor / `await` in scope drops **all** length bounds
(the callee may reallocate the buffer). See
[§Soundness](#soundness-the-only-thing-that-matters) point 5.

---

## The abstract domain — kernel interval lattice

The domain is `axle_sema_kernel::interval::Interval`
(`crates/2-sema/axle_sema_kernel/src/interval/mod.rs`) — pure, language-agnostic L0
mechanism (R-09; the kernel owns the algebra and the convergence, never
an Axle type). See [`../../overview/crate-layout.md`](../../overview/crate-layout.md)
for the L0 kernel's place in the layering.

```
Interval ::= Empty            (⊥ — no concrete value: unreachable / contradiction)
           | Range { lo, hi } (lo ≤ hi, endpoints i128; NEG_INF / POS_INF = ∓∞)
```

`top()` = `[−∞, +∞]` (⊤, every integer). Endpoints are `i128`, wide
enough to hold every `i64` (and narrower) Axle value with headroom, so
`i128::MIN` / `i128::MAX` are the `∓∞` sentinels no real value collides
with. Every arithmetic transfer **saturates** to those sentinels rather
than wrapping — an abstract bound that overflows i128 is simply
"unbounded on that side", which is sound (a superset of the concrete
set).

Lattice operations:

- **`join` (⊔)** — smallest range covering both (a control-flow merge).
- **`meet` (⊓)** — intersection, ⊥ if disjoint (constraint refinement).
- **`le` (⊑)** — subset order; ⊥ ⊑ everything.
- **`widen` / `widen_thresholds`** — the loop-fixpoint termination
  guarantee (see [§Fixpoint](#fixpoint-with-threshold-widening)).

Monotone integer transfer functions: `add` / `sub` / `mul` / `neg`
(min/max of endpoint combinations, saturating), plus the two facts that
make masked / modulo indices provable:

- **`and_mask(mask)`** — `x & maskLit` with `mask >= 0` is `[0, mask]`
  (every set bit is within the mask). This is exactly what a
  power-of-two-sized hash table's `slot = h & (cap-1)` relies on: `h &
  (cap-1) ∈ [0, cap-1] ⊂ [0, cap)`.
- **`rem_const(c)`** — `x % c` for constant non-zero `c`: `[0, |c|-1]`
  when the dividend is proven non-negative, else the symmetric signed
  remainder `[-(|c|-1), |c|-1]`.

Index-fitness is the single query codegen safety hinges on:
`Interval::fits_index(len)` = every value is in `[0, len)` (`lo >= 0 &&
hi < len`). ⊥ vacuously fits (unreachable code proves anything, and the
degenerate zero-arm `match` is guarded against reaching an index proof in
`eval`).

The lattice also carries `excludes_zero` / `excludes_neg_one` /
`is_positive` — the divisor predicates `div_guard`'s eventual
interval-backed form will consume.

---

## The abstract interpreter

Split across the `range/` submodules:

| Module | Role |
|---|---|
| `mod.rs` | Entry `run` + per-function `RangeCtx`: poison set, buffer counts, local type-ranges, widening thresholds, `param_ranges` (the parameter seeds only the interprocedural `nonneg_params` re-run supplies — empty on the intraprocedural pass, where a `Param` read is ⊤), `fn_returns` (the conditional return summaries a `Call` reads, its premise checked against the site's own argument intervals), the `nonneg` recording map drained into `HirProgram::nonneg_values`, and `ret_ranges` — every `return` value's interval **unfiltered**, which is what the summary producer narrows a premise candidate against |
| `env.rs` | The abstract state `Env = HashMap<LocalId, Interval>` + `env_get` / `env_set` / `join_env` / `widen_env` / `receiver_static_len` |
| `tyrange.rs` | The declared-integer-type value window (`int_type_range`) and the wrap clamp `env_set` confines every stored interval to (`fit_or_top`) |
| `interp.rs` | Structured statement interpreter (`exec_block` / `exec_stmt`) + the loop fixpoint (`run_loop`) + guard narrowing (`narrow_true`) |
| `eval.rs` | The expression evaluator (`eval`) — threads embedded writes, stamps index sites |
| `eval_pure.rs` | Read-only sub-expression evaluator for range bounds / loop-guard RHS (no embedded write) |

`nonneg_params` (`hir_analyses/nonneg_params.rs`) is the interprocedural tier
built on this interpreter rather than a second one: for a free function whose
every reference is a direct call it can enumerate, it seeds `param_ranges`
with the join of the callers' proven argument intervals and re-runs the same
interpretation over the callee body. See
[`lowering-stamps.md`](lowering-stamps.md) for its visibility proof — the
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
  see [§Soundness](#soundness-the-only-thing-that-matters)).

### Forward interpretation (`interp.rs`)

`exec_block` threads `env` left-to-right through the statements and the
trailing block expression. `exec_stmt` handles the full `HirStmtKind`
surface structurally:

- **straight-line code** threads the env through;
- **`if`** interprets both arms from a cloned entry env and `join_env`s
  the two exits at the merge;
- **`while` / `do-while` / `for` / `for-of`** run to a fixpoint
  (`run_loop`), then stamp the body once with the converged loop-head
  invariant;
- **`try/catch`** starts each handler from the pre-try env (a throw can
  leave the try block at any point — conservative), then joins;
- **`match` / ternary / null-coalesce** clone the env per branch and
  join;
- **compiler-inserted releases** (`Free`, `DropArray`, `ReclaimSlot`, …)
  and control markers (`Break`, `Continue`) carry no tracked write and
  pass the env through unchanged — the arm is exhaustive, so a new
  `HirStmtKind` breaks the build (CONV-003 discipline).

### Expression evaluation (`eval.rs`)

`eval(ctx, env, expr, stamp)` computes an expression's abstract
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
- `Index` — descend into receiver + idx, then (in `stamp` mode)
  `maybe_elide`: if `receiver_static_len` gives `N` and the index
  interval `fits_index(N)`, write `Elided`.
- containers (`Call`, `*Alloc`, `StructInit`, …) descend to reach nested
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

A `for v of lo..hi` seeds `v` to `[lo, hi-1]` (exclusive) / `[lo, hi]`
(inclusive) each round — **only** when the loop body never writes `v`
(`collect_binding_writes`), since a body reassignment would break the
loop-control range assumption (mirrors the demotion in
[`index_signedness`](lowering-stamps.md#index_signedness)). This is the
common `for i of 0..arr.len { arr[i] }` elision.

---

## Conditional return summaries

`super::return_summary` publishes, per function, `HirReturnBound { premise,
result }` — what the return value is proven to be **given** an interval its
integer parameters stay within. `eval`'s `Call` arm reads it and checks the
premise against the intervals that site proved; one integer argument outside it
and the result is ⊤.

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

The premise candidates come from the body's own modulus ladder — the same rungs
this section's widening uses — largest first, capped, with `[0, +inf)` last for a
body with no modulus. Nothing is published until the body **reproduces** the
premise (`result ⊑ premise`): that assume-guarantee step is what lets a caller's
own loop fixpoint carry the bound across an iteration. Recursion needs no special
case, since a callee with no summary yet reads ⊤ and a cycle's return join is
therefore ⊤, which is never published.

## Fixpoint with threshold widening

`run_loop` solves each loop to a fixpoint over the environment, then
stamps its body once with the **converged loop-head invariant** — an
over-approximation of every iteration's state, which is what makes an
elision *inside* a loop sound.

```
head ← entry (+ induction seed)
repeat up to WIDEN_ROUND_LIMIT (32):
    body_exit ← transfer(head)            # one dry iteration (stamp = false)
    cand      ← join_env(head, body_exit) # (+ re-seed induction)
    widened   ← widen_env(head, cand)     # the termination lever
    if widened == head: converged; break
    head ← widened
stamp_head ← converged ? head : ⊤ (empty env)   # cap exhaustion ⇒ no elision
transfer(stamp_head, stamp = true)        # the real stamping pass
```

Plain interval widening (`Interval::widen`) pushes any outward-moving
endpoint straight to ∓∞ so the ascending chain stabilises in one step.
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
`WIDEN_ROUND_LIMIT = 32` caps the rounds; exhausting it falls back to the
⊤ stamping head — every index stays `Checked`, sound and just
unoptimised.

---

## Soundness — the only thing that matters

A wrongly-elided bounds check is a memory-safety hole (an OOB read/write
with the trap removed), so the analysis is conservative *by
construction*. Five load-bearing guarantees:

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

5. **Length read from codegen's exact source (`receiver_static_len`).**
   The length `N` proven against is read from the identical source codegen
   builds the GEP against — `direct_array.and_then(static_array_len)
   .or(static_buf_count)`: the static-array element count of the
   pointer-peeled receiver type first, then a `Local` receiver's
   `static_buf_count` (a `T[N]` / `malloc<T>(N)` const-count buffer). A
   dynamic `T[]` (runtime length) has no compile-time `N`, so **this
   interpreter** leaves it `Checked`; the only way a dynamic `T[]` elides
   is the lowering-time *symbolic* length bound described under
   [§Sibling stamp source](#sibling-stamp-source-lowering-time-length-bound-elision),
   which proves `i < length(arr)` against the array's own runtime header
   rather than a compile-time `N`. Proving `idx < N` here bounds the very
   allocation the `inbounds` GEP is built against.

---

## Sibling: identical-guard elision (`bounds_dom`)

`hir_analyses/bounds_dom/` writes the same `check: BoundsCheckPolicy` field
as `range`, from a different kind of proof. `range` proves *what the index
is*; `bounds_dom` proves *that the guard already ran*. It never reasons
about a value at all, which is why it reaches indices no interval can bound
— an element loaded out of another array, a hash, a value read from a
parameter.

**The rule.** A later access `A` drops its guard when an earlier access `D`
in the same **region** named the same base place and the same index
expression. Same expression means codegen would emit the identical
predicate on the identical value, so `D`'s surviving `icmp uge idx, N` is
literally `A`'s. That is why no lower-bound premise appears: the guard is
**unsigned**, so it discharges `idx < 0` and `idx >= N` in one compare.
(This is the whole difference from its schedule neighbour
`bounds_redundancy`, whose rule compares *different* offsets `v + kD` /
`v + kA` and therefore does need an independent `v >= 0` — a premise
`index_signedness` cannot supply for an index loaded out of an array.)

**The region.** One dominator set of `(base, index)` signatures is threaded
along a stretch of code that runs unconditionally, in a fixed order, once:

| Construct | Effect on the region |
|---|---|
| statement → next statement in a block | continues — *k* runs before *k+1* on every path to *k+1* |
| an `if` condition → its `then` / `else` body | continues, inside a pushed frame: what the branch proves dies at the join, what preceded it survives |
| a nested `{ … }` block | continues |
| `break` / `continue` | neutral — evaluates nothing, only truncates the block |
| a loop body | fresh region — the latch may move the index before the next iteration, which this forward walk does not model |
| everything else (`return`, `throw`, `try`, a compiler-inserted release) | clears the set, children re-entered as fresh regions |
| a call, `&&`, `??`, a ternary, a `match` (inside an expression) | clears the set, each child re-entered fresh |

This is what covers the read-then-write pair a guard clause produces —
`if (nd < dist[v]) { dist[v] = nd; }` emits one guard, not two.

**What can invalidate a live proof, and does.** A write to a binding, a
store through a `Field` / `Deref` place, an `&x`, and a `let` rebinding of a
binding the signature reads. An **element** store (`arr[i] = …`) does not:
it moves neither the base pointer, the index, nor the compile-time length.
Every clear sweeps **every** frame of the scope stack, so a write inside a
branch body kills the proof the enclosing region established and the pop
cannot bring it back — the asymmetry that makes the pop a sound merge
rather than a guess.

**Length.** Only a receiver with a compile-time length participates (a
static array, or a `Local` carrying `static_buf_count`), so the two accesses
guard against the same `N`. `buf_count` runs earlier and clears the count on
any re-bound local, so a surviving count names a single-assignment binding.
A runtime-length `T[]` is left `Checked`.

Like every stamp on this page it only ever writes `Elided`, so an un-run
pass keeps every guard.

---

## Sibling: signed div/mod guard elision (`div_guard`)

`hir_analyses/div_guard.rs` populates `HirProgram::div_guard_safe:
HashSet<HirNodeId>` — the `ArithBinary` `Div` / `Mod` nodes whose divisor
is provably `>= 1`. Codegen (`ops::arith`) drops the whole signed UB
guard for a node in the set.

**Why `>= 1` kills the whole guard.** A signed `div`/`mod` traps in two
shapes, and a positive divisor makes **both** impossible at once:

- `divisor == 0` — the divide-by-zero trap;
- `divisor == -1 && dividend == INT_MIN` — the `sdiv` overflow trap
  (`INT_MIN / -1` is not representable).

So when the divisor is proven `>= 1` the guard is dead, and dropping it
lifts the `idiv`'s panic edge off the loop's critical path — unblocking
LLVM loop scheduling.

**Proof rule — sound, intentionally narrow.** The divisor is accepted as
`>= 1` **only when it is a positive integer literal** (`>= 1`). That is
the sole shape whose value is fixed at compile time and cannot wrap.

A **variable** divisor proven `>= 1` by *arithmetic reasoning over the
surface syntax* is refused here. Axle integers wrap in two's complement, so a
"monotone" local (`let d = 1; d += C`) can wrap past `INT_MAX` back to `0` /
`-1`, at which point the elided guard was the only thing between the program
and a `SIGFPE` / an `INT_MIN / -1` overflow. This is exactly the wrap trap
`range`'s `fit_or_top` / `env_set` clamps defend against.

### `positive_range` — the sound recovery of the variable-divisor case

The variable divisor is recovered by a sibling pass rather than by relaxing
the rule above. `hir_analyses::positive_range` (`requires = ["div_guard",
"range"]`) reads the divisor's **converged interval** out of
`HirProgram::nonneg_values` — which `range` drains there for every `Div` /
`Mod` site whose operands it proved non-negative — and adds the node to
`div_guard_safe` when `Interval::is_positive` holds.

The distinction that makes it sound is where the bound comes from. That
interval is already confined to the divisor's two's-complement value range by
the range engine's widening and its `fit_or_top` / `env_set` clamps, so an
interval reporting `lo >= 1` genuinely excludes both `0` and `-1` — the two
signed-`idiv` trap inputs — where surface arithmetic reasoning does not. A
positive divisor kills the whole signed guard at once (`divisor == 0` **and**
`divisor == -1 && dividend == INT_MIN`), so codegen's `ops::arith` drops it
off the `idiv`'s critical path; the codegen read is the same
`div_guard_safe.contains(node_id)` test either pass's stamp lands in.

`positive_range` only ever *adds* to the set, so an un-run pass leaves the
strict literal-divisor classification of `div_guard` untouched — the same
default-safe direction, and the reason it too carries no `analyses_run` bit.

**Belt-and-braces.** A literal divisor is usually strength-reduced to a
magic multiply by `codegen::ops::const_div` (no `idiv`, no guard at all),
so this stamp is the residual path for the literal `idiv` sites that
survive that rewrite. Like `range`, it is default-safe: an empty set (or
un-run pass) keeps every guard — correct, just unoptimised — so it
carries no `analyses_run` bit.

---

## See also

- [`relational.md`](relational.md) — the **relational** bounds engine that
  runs *after* these passes and closes what they cannot: cross-variable
  chains (`i < n <= a.length`), variable AND-masks, and container class
  invariants (`keys[h & self.mask]`). Where `range` bounds against a
  constant, it reasons between variables.
- [`lowering-stamps.md`](lowering-stamps.md) — the sibling per-node
  stamps (`index_signedness` feeds the same GEP path; `scalar_signedness`
  the same wrap-aware signedness discipline)
- [`../../overview/crate-layout.md`](../../overview/crate-layout.md) — the
  L0 `axle_sema_kernel` (interval lattice + dataflow engines) and R-09
- [`shape.md`](shape.md) · [`effects.md`](effects.md) — the other analyses
- `crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs` — the `Elided`
  consumer (bounds-check emission)
