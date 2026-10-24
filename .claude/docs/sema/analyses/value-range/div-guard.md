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
  div_guard ──► positive_range                float_divisor
  (literal)     (interval >= 1)               (flow walk, float non-zero)
       │               │                              │
       └──────► plan on the Div / Mod node ◄──────────┘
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

## `float_divisor` — the non-zero proof for a float `/` and `%`

A float division by zero is an error rather than `±Inf`, so codegen guards it
with `fcmp oeq divisor, 0.0` and a panic edge — a branch that blocks hoisting and
vectorising the division. `hir_analyses::float_divisor` (`requires =
["div_guard", "range"]`, scheduled after `positive_range`) stamps the node's plan when the
divisor is proven not `±0.0` where it is evaluated. A `NaN` divisor passes the
guard (`x / NaN` is not a zero-divide), so a proof only has to exclude the two
zeros.

| Rule | Proves the divisor non-zero when |
|---|---|
| Literal | it is non-zero in the division's own type (an `f32` literal that flushes to `0` is refused) |
| Conversion | it is an integer-to-float cast, a widening or a checked narrowing of a non-zero operand (magnitude `≥ 1` never rounds to zero), or a negation of one. An integer-to-float cast also qualifies when `range` proved its operand `≥ 1` (`(k & 255) + 1`), read from `nonneg_values` |
| Dominating test | a comparison against a constant excludes zero — `if (d > c)`, `d >= c` with `c > 0`, `d != 0.0`, `if (d == 0.0) { return; }` — and the binding is not written in between |
| Sum | a strictly positive term plus a non-negative one (`x * x + 1.0`) |

The comparison rule is exact: a test proves `d != 0` iff the same test evaluated
at `d = 0` gives the opposite outcome, which needs no special case for `NaN`.
Facts survive `if` / `else`, early exits, `&&`, `||`, `!` and the ternary; they are
dropped on any write, around `try`, at a loop head for a binding the loop writes,
and intersect at branch merges. An address-taken or closure-captured binding never
holds a fact.

Refused on purpose: a product of non-zero floats (it can underflow to zero) and a
float narrowing (it can flush to zero).

A compound `x /= d` / `x %= d` has no node of its own to carry a plan, so the
builder (`hir_builder/expr/assignment/compound.rs`) lowers a float one as
`x = x / d` when the place is a binding or a field chain over bindings (re-reading
it is free and both spellings emit the same load, divide and store), the two
operands share the slot's type and the divisor is not a literal zero (the compound
path does not report it). The divisor proofs then reach it through the
stand-alone division. An indexed place (`a[i] /= d`) keeps the single-evaluation
compound and its guard; so does an integer compound, whose signedness witness and
guard the compound path fixes (`assign::apply_arith_op`).

The proof rides on the existing `DivGuard::ProvenPositiveDivisor` half, which on a
float division means "not `±0.0`"; the integer-only `INT_MIN / -1` clause has no
float counterpart, so no new variant and no schema bump.

Guards, each proven case paired with a keep-the-guard neighbour:

- `float_divisor_proven_nonzero.axle` against `float_divisor_unproven_keeps_guard.axle`,
  read by `crates/6-tools/axle_cli/tests/integration/float_div_guard_ir.rs`, plus
  the pass's own unit tests;
- seven `float_divisor_<shape>_keeps_guard.axle` samples (`do`/`while` body, `for`
  update, `catch` handler, `defer` body, `match` arm, ternary arm, narrowing cast),
  each dividing by a value that an earlier proof does not cover;
- `float_divisor_compound_proven.axle` against
  `float_divisor_compound_unproven_keeps_guard.axle`, for the compound spelling;
- `float_divisor_masked_cast_proven.axle` against
  `float_divisor_unbounded_cast_keeps_guard.axle`, for the range-bounded cast.

The IR test holds that the compare stays where it must, and the sample's
`EXPECTED_EXIT: 1` holds that the program traps. The pass entry is `run` in
`float_divisor/run.rs`.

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
