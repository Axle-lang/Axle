# Signed div/mod guard elision (`div_guard`)

`hir_analyses/arithmetic/div_guard.rs` stamps `DivGuard::ProvenPositiveDivisor` on each
`ArithBinary` `Div` / `Mod` node whose divisor is provably `>= 1`. Codegen
(`ops/div_guard.rs`, reached from `ops/arith.rs`) drops the whole signed UB guard for a node carrying that plan.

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
  x / 4          literal 4 >= 1            stamped by div_guard
  x / d          d in [1, 100]             stamped by positive_range
  x / d          d in [-1, 100]            guard kept (-1 is still possible)
```

## Where the stamp comes from

```text
  range ──fills──► HirProgram::nonneg_values  (node id -> Interval)
                          │
                          ▼ reads
  div_guard ──► positive_range
  (literal)     (interval >= 1)
       │               │
       └──────► plan on the Div / Mod node
                          │
                          ▼ read by
            codegen ops/div_guard.rs  (from ops/arith.rs)
```

## Proof rule — sound, intentionally narrow

The divisor is accepted as `>= 1` **only when it is a positive integer
literal** (`>= 1`). That is the sole shape whose value is fixed at compile
time and cannot wrap.

A **variable** divisor proven `>= 1` by *arithmetic reasoning over the
surface syntax* is refused here. Axle integers wrap in two's complement, so a
"monotone" local (`let d = 1; d += C`) can wrap past `INT_MAX` back to `0` /
`-1`, at which point the elided guard was the only thing between the program
and a `SIGFPE` / an `INT_MIN / -1` overflow. This is exactly the wrap trap
`range`'s `fit_or_top` / `env_set` clamps defend against.

---

## `positive_range` — the sound recovery of the variable-divisor case

The variable divisor is recovered by a sibling pass rather than by relaxing
the rule above. `hir_analyses::positive_range` (`requires = ["div_guard",
"range"]`) reads the divisor's **converged interval** out of
`HirProgram::nonneg_values`, the map `range` fills (`set_nonneg_values`) with
the node ids it proved `>= 0`, each with its interval. It stamps the node's
plan when `interval_proves_positive` (`hir_analyses/shared/nonneg_facts.rs`)
holds. That reader is not
`Interval::is_positive`: the two differ on ⊥, which reads as *vacuously*
positive and would drop the guard from a divisor the analysis believes cannot
exist — a divisor that has no value cannot be `>= 1`. An empty or crossed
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
un-run pass leaves the strict literal-divisor classification of `div_guard`
untouched — the same default-safe direction, and the reason it too carries no
`analyses_run` bit.

### The operand signs, stated one side at a time

`range` also states, on the division node itself (`DivFacts::lhs_range` /
`rhs_range`), which operands it proved `>= 0` — each on its own. Codegen reads
the pair two ways: both proven selects `udiv`/`urem`; either proven makes
`INT_MIN / -1` impossible (a dividend `>= 0` is not `INT_MIN`, a divisor
`>= 0` is not `-1`), so the signed guard shrinks to its zero-divisor clause.
Neither proof says anything about zero — that stays `DivGuard`'s answer.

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

---

## See also

- [range.md](range.md) — the interval-based recovery path via `positive_range`
- [interval-domain.md](interval-domain.md) — the lattice predicates (`is_positive`, `excludes_zero`)
- [bounds-dom.md](bounds-dom.md) — identical-guard elision
- [../value-range.md](../value-range.md) — parent index

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Divisor that is a parameter of a method, or of a function not fully visible | Not seeded by `range` (intraprocedural); the interprocedural seed covers only fully-visible free functions | `hir_analyses::arithmetic::nonneg_params` (`arithmetic/nonneg_params.rs`), which calls `range::interpret_with_param_seeds` |
| Bodies carried from the stdlib build (generic) and async frame bodies | Not re-interpreted by `range`; their decisions were frozen earlier | The skip in `bounds/range/driver.rs` (`run`) |
| Product of non-zero floats, float narrowing (`FloatTruncation`) | Refused by design: the cast can underflow or flush to zero | Would need a float interval domain; the kernel carries integers only |
| Integer variable divisor proven by surface arithmetic (`let d = 1; d += C`) | Refused by design: `+` wraps, so only `range`'s clamped intervals count | Not wired, and must stay so; the proof has to come from `range` |
