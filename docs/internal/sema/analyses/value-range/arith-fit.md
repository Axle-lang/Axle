# Arithmetic fit — does an integer operation stay inside its type?

**What.** The overflow obligation of an integer `+ - *`, unary `-`, compound assignment and `++ --`.

**Why.** A proven operation gets `nsw` / `nuw`, allows modular rewrites, and under a trapping policy loses its abort.

**How to read it.** The policy, the four carriers, the writers, the readers, then what can be proven.

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| `exactness.fit` (`ArithFit`) on `HirArithBinary`, `HirUnaryExpr`, `HirCompoundExpr`, `HirIncDecExpr` | `range`, `loop_bounds_hoist`, `array_copy` lowering, `auto_vectorize`, through `set_fit` | the exact result lies in the type window | codegen `ops::overflow` | `Unproven`: the plain instruction, or the checked one under `Traps` |

An integer `+ - *`, unary `-`, `+= -= *=` and `++ --` poses a question: does its
exact result lie inside the window of its type? Under the wrapping policy the answer
buys the flagged instruction (`nsw` / `nuw`) and a rewrite that needs a result that
cannot wrap; under the trapping policy it also removes the abort. The kernel
answers it once
(`axle_interval::arith_fit`: `Window`, `ArithObligation`, `arith_verdict` →
`FitVerdict::{Proven, Unproven}`); sema stamps the answer on the node; codegen reads it.

```text
   ┌ the source ─────────────┐        ┌ the engine ───────────────┐
   │ ArithOverflow (meaning) │        │ ArithFit (verdict)        │
   │ Exact Wrapping          │        │ Unproven (default) Proven │
   │ Saturating Reported     │        │ ProvenBothWays            │
   │ persisted               │        │ Stamped<ArithFit>, not    │
   │                         │        │ persisted                 │
   └────────────┬────────────┘        └─────────────┬─────────────┘
                └──────── OverflowSafety { meaning, fit } ────────┘
                         on HirArithBinary.exactness
```

## The policy

What the plain operator (`ArithOverflow::Exact`) does outside the width is
`ArithOverflow::PLAIN_OPERATOR`, a `PlainOverflow`: `Wraps` (the plain
instruction) or `Traps` (the overflow intrinsic and an abort). It is the only
place the choice is made: `OverflowSafety::can_trap` and `permits_modular_rewrite`
answer for the passes (their `_under` forms take the policy as an argument, so a
test holds both), and `ops::overflow` for the instruction.

| Policy | Unproven plain operation | `can_trap` | Modular rewrites |
|---|---|---|---|
| `Wraps` | `add` / `sub` / `mul` | never | always |
| `Traps` | `llvm.*.with.overflow` and an abort | until proven | only when proven |

The cost of `Traps` is not the branch but the loop it sits in: an abort in a loop
body keeps LLVM from vectorising it, so a sum over an array runs scalar. A
design that keeps the abort out of a reduction's loop body (accumulate without
the check, test once after the loop) has to precede switching the default.

## The four carriers

The pair rides the field `exactness` of every payload whose result can leave its
width:

| Payload | Source | Operands the engine reads |
|---|---|---|
| `HirArithBinary` | `a + b`, `a - b`, `a * b`, the intent methods | the two operand intervals |
| `HirUnaryExpr` | `-x` (inert for `!` and `~`) | the operand interval, `ArithKind::Neg` |
| `HirCompoundExpr` | `x += v`, `-=`, `*=` (inert for `/=`, `%=`, bitwise) | the target's interval before the update, and `v` |
| `HirIncDecExpr` | `x++`, `x--`, `++x`, `--x` | the target's interval, and the constant `1` |

Lowering writes `Exact` on a plain operator; the intent methods write their own
meaning. String `+=` stays the concatenation `s = s + t`. The compound, increment and unary stamps are read when the target is
a local the interpreter tracks; an indexed, field or dereferenced target holds no
interval and keeps its check.

## Who writes the verdict

`OverflowSafety::set_fit` is the only door. A refusal never replaces anything: a
node no analysis reached keeps its check, the safe direction.

| Writer | Rule | Stamp |
|---|---|---|
| `hir_analyses::range` (`carry::arith_fit`, `compound_fit`, `inc_dec_fit`, `neg_fit`) | the operand intervals give a result inside the type's window | `ArithFit` / `OperandsFitTheWindow` |
| `loop_bounds_hoist::exactness` | the precheck proves the formed index in `[0, 2^(bits-1))`; the operands' signs rule out the overflow of a signed type's window (the `nsw` argument); an unsigned operation is never stamped, because the modular argument lets `254 + 3` wrap onto a covered value | `LoopBoundsHoist` / `HoistedPrecheck` |
| lowering of `array_copy` | a position counter walking a buffer in memory | `Lowering` / `SynthesisedInRange` |
| `auto_vectorize` (`leave/chunk.rs`, `exactness_of`) | a claim of the vectoriser's plan that a synthesised index addition cannot wrap; without a claim it states `Wrapping` | `AutoVectorize` / `SynthesisedInRange` |

`Proven` is the window of the node's own signedness. `ProvenBothWays` also holds
the result in the unsigned window, which a signed sum or difference earns when both
operands and the result are non-negative: it carries `nuw` beside `nsw`.
`set_fit` keeps the stronger claim: a verdict not strictly stronger than the one
held is dropped, so no pass narrows `ProvenBothWays` to `Proven` and a proof keeps
the attribution of the pass that made it.

Only an `Exact` node reads the verdict (`is_proven_exact`): a wrapping, saturating
or reporting node has a defined result outside the window, and a no-overflow flag
on it would turn that result into `poison`.

## Who reads it

Codegen's `ops::overflow` is the one table over `(meaning, fit)`: proven → `nsw`
(signed) / `nuw` (unsigned) from the node's signedness, `nuw nsw` for a signed
`ProvenBothWays`, a proven product plain;
unproven → the plain instruction under `Wraps`, and under `Traps`
`llvm.{s,u}{add,sub,mul}.with.overflow` and a guard that aborts with
`integer overflow in <type> <operation>`; wrapping → the plain instruction;
saturating → `llvm.{s,u}{add,sub}.sat`, a product through the overflow intrinsic
and a select of the bound of its sign; reported → the overflow pair as a
`T | null`. A unary `-`, a compound `+= -= *=` and `++` / `--` read the same table
through their own `exactness`: `Proven` is the flagged instruction, `Unproven` the
plain one (the checked one under `Traps`), `Wrapping` the plain one. A float, vector or bitwise step has no
overflow to decide.

## What the interpreter can prove

The verdict needs both operand intervals finite on the side that matters. Three
shapes give a loop-carried value one:

| Shape | Why the interval is bounded | Stamped |
|---|---|---|
| a `for v of lo..hi` body steps a local by a literal in one statement of its own and writes it nowhere else | at most one step per iteration, at most `hi - lo` iterations: the local holds `[c0, c0 + step * trips]` at every loop head and after the loop (`hir_analyses::range::counter`) | `c += 1`, `c++`, `c = c + 1` |
| `while (i < n) { …; i++ }` over an integer `n` | the guard narrows `i` below `n`, and `n` is met with the window of its type: `i < i32::MAX` | the `i++` |
| `if (x > -100 && x < 100) { -x }` | the guard narrows `x` above the type's minimum | the `-x` |

Which way it errs: a counter whose range is unbounded (`0..n` for an unknown `n`),
whose step sits under a branch or in a nested statement, that a second statement
writes, or whose bound leaves the width, gets no pin and keeps its check. The
recogniser of the step and the count of writes are `axle_sema_facts::loops`'s; a
wrapping step is not read as a step (`step_delta`), since it goes back to the
bottom of the type.

The per-block arithmetic cache serves every node that cannot trap (`can_trap`):
a second node over the same SSA operands reuses the first. A checked node stays
per site, each keeping its own guard.

## Passes that move or rewrite an operation

`OverflowSafety::can_trap` and `permits_modular_rewrite` are the questions a pass
asks. `licm` hoists an operation that can trap only to where it would have run
first anyway (the body of a `do-while`, or of a `for-of` over a non-empty literal
range, with nothing observable ahead of it); `strength_reduce` rewrites a
product to a shift, and `auto_vectorize` builds a lane-wise operation, only for an
operation `permits_modular_rewrite` accepts; CSE keys on the meaning. Compiler-built
arithmetic that wraps by design (`mersenne_modulo`, the precheck sums of
`loop_bounds_hoist`) states `Wrapping`, never an exact operation it hopes is in range.

## Landmines

- A new transform that rebuilds an `HirArithBinary`, `HirUnaryExpr`,
  `HirCompoundExpr` or `HirIncDecExpr` from a user node copies `exactness` whole,
  or the meaning is lost and a wrapping hash starts to trap.
- `OverflowSafety::default()` is `Exact` + `Unproven`: a fixture that builds a node
  and expects a plain `add` must say `Wrapping`.
- A refusal of the engine is silent: nothing is written, the check stays.
- A fission of a loop (`array_idioms`) copies the header's range into the bulk op
  and keeps the header in the residual loop: the copy takes fresh node ids, or the
  program holds two nodes under one id.

Guard: the `set_fit` tests in `axle_hir_core/src/verdict/arithmetic/arith.rs`.

## See also

- [`range.md`](range.md) — the interpreter whose ranges prove the fit.
- [`div-guard.md`](div-guard.md) — the same question asked of a division.
