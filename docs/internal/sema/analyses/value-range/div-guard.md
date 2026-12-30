# Signed div/mod guard elision (`div_guard`)

**What.** The elision of the signed `div` / `mod` guard when the divisor is provably `>= 1`.

**Why.** The guard is a panic edge on the loop critical path, and it blocks `licm`, `cse` and vectorisation.

**How to read it.** Why `>= 1` is enough, where the stamp comes from, then the two proof rules.

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| the `DivGuard::ProvenPositiveDivisor` plan on a `Div` / `Mod` node | `div_guard` (transform row), then `positive_range` | the divisor is `>= 1`, so neither trap can fire | codegen `ops/div_guard.rs`; `HirArithBinary::division_cannot_trap` | the whole signed guard stays |

`hir_analyses/arithmetic/div_guard.rs` stamps `DivGuard::ProvenPositiveDivisor` on each
`ArithBinary` `Div` / `Mod` node whose divisor is provably `>= 1`. Codegen
(`ops/div_guard.rs`, reached from `ops/arith.rs`) drops the whole signed UB guard for a node carrying that plan.

It runs as a **row of the post-check transform table**, directly before `licm`.

`licm`, `cse` and `auto_vectorize` each `requires` it. `HirArithBinary::division_cannot_trap`
reads the stamp, and a division it proves cannot trap is the one those rows may lift,
share or widen.

The row is `Optimise` tier (`Transform::DivGuard`). Without it every division keeps its
guard, which is correct and slower.

## Why `>= 1` kills the whole guard

A signed `div`/`mod` traps in two shapes, and a positive divisor makes
**both** impossible at once:

- `divisor == 0` — the divide-by-zero trap;
- `divisor == -1 && dividend == INT_MIN` — the `sdiv` overflow trap
  (`INT_MIN / -1` is not representable).

| Divisor | `divisor == 0` trap | `divisor == -1` trap |
|---|---|---|
| `0` | yes | no |
| `-1` | no | yes, when the dividend is `INT_MIN` |
| `1`, `2`, … | no | no |

So when the divisor is proven `>= 1` the guard is dead, and dropping it
lifts the `idiv`'s panic edge off the loop's critical path — unblocking
LLVM loop scheduling.

```text
  x / 4          literal 4 >= 1                    stamped by div_guard
  x / d          d : i32<1..9>, never written      stamped by div_guard
  x / d          d : i32<0..9>                     guard kept (0 is a value of the window)
  x / d          d : i32<-3..9>                    guard kept (0 and -1)
  x / d          d in [1, 100] by range            stamped by positive_range
  x / d          d in [-1, 100] by range           guard kept (-1 is still possible)
```

## Where the stamp comes from

```text
  literal ─────────────┐
  BoundedSlots window ─┤──► div_guard (transform row, before licm) ──┐
  (floor >= 1)         │                                             │
                                                                     ▼
  range ──fills──► HirProgram::nonneg_values              plan on the Div / Mod node
                          │                                          ▲
                          ▼ reads                                    │
                   positive_range (analysis, after every motion) ────┘ folds in
                                                                     │
                                                                     ▼ read by
                                                   codegen ops/div_guard.rs  (from ops/arith.rs)
```

## Proof rule — sound, intentionally narrow

The divisor is accepted as `>= 1` in two shapes, **both stated by the program** and so true
wherever a later transform moves the division:

- a **positive integer literal** (`>= 1`), whose value is fixed at compile time and cannot wrap;
- a **read of a bounded slot** whose declared window has a floor `>= 1`
  (`axle_sema_facts::int::bounded_slots::BoundedSlots`): a local or parameter the body neither
  writes nor takes the address of. Every store into such a slot went through the window check, so
  the window is a premise, and an address is the one channel that skips the check, which is why a
  slot whose address is taken is refused along with one that is reassigned. A window that
  contains `0` or a negative value proves nothing, so `i32<0..9>` and `i32<-3..9>` keep the guard,
  and a read of a slot that is not in the function's tables (an id with a hole, or declared twice)
  is not a premise either.

A **variable** divisor proven `>= 1` by *arithmetic reasoning over the
surface syntax* is refused here. Axle integers wrap in two's complement, so a
"monotone" local (`let d = 1; d += C`) can wrap past `INT_MAX` back to `0` /
`-1`, at which point the elided guard was the only thing between the program
and a `SIGFPE` / an `INT_MIN / -1` overflow. This is exactly the wrap trap
`range`'s `fit_or_top` / `env_set` clamps defend against.

---

## `positive_range` — the sound recovery of the variable-divisor case

The variable divisor is recovered by a sibling pass rather than by relaxing
the rule above.

`hir_analyses::positive_range` (`requires = ["range"]`) runs in the analyses phase.
It runs after the `div_guard` transform row and after every motion row. The
whole-pipeline order tests pin that order, because no `requires` can name a row of
another table.

`positive_range` reads the divisor's **converged interval** out of
`HirProgram::nonneg_values`. The map `range` fills (`set_nonneg_values`) holds the node
ids it proved `>= 0`, each with its interval. It stamps the node's plan when
`interval_proves_positive` (`hir_analyses/shared/nonneg_facts.rs`) holds.

That reader is not `Interval::is_positive`. The two differ on ⊥: it reads as
*vacuously* positive, and would drop the guard from a divisor the analysis believes
cannot exist. A divisor that has no value cannot be `>= 1`. An empty or crossed
interval therefore proves nothing, exactly like an absent entry.

The distinction that makes it sound is where the bound comes from. That
interval is already confined to the divisor's two's-complement value range by
the range engine's widening and its `fit_or_top` / `env_set` clamps, so an
interval reporting `lo >= 1` genuinely excludes both `0` and `-1` — the two
signed-`idiv` trap inputs — where surface arithmetic reasoning does not. A
positive divisor kills the whole signed guard at once (`divisor == 0` **and**
`divisor == -1 && dividend == INT_MIN`), so codegen's `ops::arith` drops it
off the `idiv`'s critical path; the codegen read is the node's `DivGuard`,
which either pass's proof lands on.

`positive_range` only ever *folds a `>= 1` proof into* the node's plan, so an
un-run pass leaves the strict literal / window classification of `div_guard`
untouched — the same default-safe direction, and the reason it too carries no
`analyses_run` bit.

Why `range` may not simply run first: an interval is true at the position of the node it
describes, and `licm` lifts a `let x / d` into the preheader of a loop that may never run. A divisor
`>= 1` only under `while (d > 0)` would then divide by zero at the preheader. A window is true at
every position, a flow fact is not, so the flow facts wait until the last motion row has run.

### The operand signs, stated one side at a time

`range` also states, on the division node itself (`DivFacts::lhs_range` /
`rhs_range`), which operands it proved `>= 0` — each on its own. Codegen reads
the pair two ways: both proven selects `udiv`/`urem`; either proven makes
`INT_MIN / -1` impossible (a dividend `>= 0` is not `INT_MIN`, a divisor
`>= 0` is not `-1`), so the signed guard shrinks to its zero-divisor clause.
Neither proof says anything about zero — that stays `DivGuard`'s answer.

The claim carries `Reason::ProvenNonNegativeCount`, so only an interval that
proves non-negativity is stated; any other interval is stated as nothing, since
no `Reason` names a signed bound.

### The writers of `DivFacts`

Each field has one named door: `set_guard`, `set_lhs_range`, `set_rhs_range`
(`axle_hir_core::verdict::arithmetic::div`). No pass assigns the field.

`set_guard` drops a plan equal to the one held, so the provenance stays with the pass
that established the value. A half that fuses to the same plan does not take the
credit. For example, the loop-invariant proof arriving at a plan already
`MagicMultiplyProvenPositive`.

A fusion that changes the value is attributed to the half that completed it. So the
two proofs behind `MagicMultiplyProvenPositive` are not both visible in the stamp.

The operand ranges are written whole every round, "nothing proven" included.

### Belt-and-braces

A literal divisor is usually strength-reduced to a magic multiply by
`codegen::ops::const_div` (no `idiv`, no guard at all), so this stamp is the
residual path for the literal `idiv` sites that survive that rewrite. Like
`range`, it is default-safe: an unstamped node (or un-run pass) keeps every guard
— correct, just unoptimised — so it carries no `analyses_run` bit.

---

## Float division carries no guard

A float `/` and `%` follow IEEE-754 (`x / 0.0` is `±Inf`, `0.0 / 0.0` and
`x % 0.0` are `NaN`), so there is nothing to elide: codegen emits a bare `fdiv` /
`frem` and sema stamps no plan on a float division. `div_guard` itself leaves a
float result type unstamped. The integer divisor stays the only subject of this
page; its literal `0` is rejected by E0019, a float divisor never is.

`float_division_ieee.axle` divides by a run-time zero and must exit `0` with
`Inf` / `NaN`; `crates/6-tools/axle_cli/tests/integration/float_div_ieee_ir.rs`
holds `main`'s body at `-O0` free of any divisor-guard block and of the panic
call, and requires its bare `fdiv` / `frem`.

A declared window is a safe premise for a parameter too: a bounded parameter of
an `extern` function or an `extern "C"` export is refused (**E0822**), so no
foreign caller can pass a value outside it.

---

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Divisor that is a parameter of a method, or of a function not fully visible | Not seeded by `range` (intraprocedural); the interprocedural seed covers only fully-visible free functions | `hir_analyses::arithmetic::nonneg_params` (`arithmetic/nonneg_params/`), which calls `range::interpret_with_param_seeds` |
| Bodies carried from the stdlib build (generic) and machine frame bodies | Not re-interpreted by `range`; their decisions were frozen earlier | The skip in `bounds/range/driver.rs` (`run`) |
| Integer variable divisor proven by surface arithmetic (`let d = 1; d += C`) | Refused by design: `+` wraps, so only `range`'s clamped intervals count | Not wired, and must stay so; the proof has to come from `range` |
| A bounded divisor read through a widening cast (`x : i64 / d : i32<1..9>`) | Not read: the divisor node is the cast, not the slot | `Divisor::of` in `div_guard.rs`, peeling a value-preserving cast |

## See also

- [range.md](range.md) — the interval-based recovery path via `positive_range`
- [interval-domain.md](interval-domain.md) — the lattice predicates (`is_positive`, `excludes_zero`)
- [bounds-dom.md](bounds-dom.md) — identical-guard elision
- [../value-range.md](../value-range.md) — parent index
