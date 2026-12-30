# Loop lowering — `HirLoopBuilder`, the range induction and the hoisted prechecks

**What.** How `while`, `do`-`while`, `for` and `for-of-range` loops become header, body, latch and exit blocks, and which facts each loop shape reads from sema before it emits anything.

**Why.** A loop is where a missed fact costs most: an unsigned counter read as signed, or a bounds check left inside the loop, is paid on every iteration. Each loop shape reads its facts from sema and states them once. The bulk rewrites of a loop and the metadata a loop carries are separate questions, covered in [`bulk-idioms.md`](bulk-idioms.md) and [`loop-metadata.md`](loop-metadata.md).

**How.** `HirLoopBuilder` (`loops/builder.rs`) builds the blocks for `while`, `do`-`while` and C-style `for`. `loops/range/` builds the range form with a header φ. Both push their body through `loops/emit.rs::lower_iteration`, which owns the loop context and the per-iteration teardown.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| `while`, `do`, `for`, `for of` | `loops/lowerers.rs` | `lower_while`, `lower_for_loop`, `lower_for_of` |
| Range induction | `loops/range/lower.rs` | `for_of_range` |
| Hoisted bounds prechecks | `loops/precheck.rs` | `emit_bounds_prechecks` |

## Which shape, which door

| Loop | Builder | Induction | Blocks | Prechecks |
|---|---|---|---|---|
| `while` | `HirLoopBuilder`, `LoopShape::While` | in the body | header, body, exit | the preheader, when stamped |
| `do { } while` | `HirLoopBuilder`, `LoopShape::DoWhile` | in the body | body, header, exit | none: `lower_do_while` passes none |
| C-style `for` | `HirLoopBuilder`, `LoopShape::For` | `init` and an update block | header, body, update, exit | after `init` seeds the induction |
| `for i of lo..hi` | `loops/range/` | a header φ | header, body, latch, exit | the preheader, when stamped |
| codegen walks (free, fill, join) | a `CountedLoop` region | `walk.iv()` | header, body, latch, exit | none |

## Architecture

```text
loops/
├── mod.rs            — wiring and the re-exports the statement dispatcher reads
├── shape.rs          — the LoopShape enum and its block labels
├── builder.rs        — HirLoopBuilder: the shared plumbing every shape runs once
├── lowerers.rs       — lower_while / lower_do_while / lower_for_loop / lower_for_of,
│                       and the stamped directive → vectorise hint
├── emit.rs           — the phases that surface runs: which blocks exist, what the
│                       header tests, what an iteration owes at its end, which
│                       branch carries !llvm.loop
├── range/            — for-of-range specialised
│   ├── mod.rs        — for_of_range: phi-driven induction (header φ)
│   ├── blocks.rs     — the range loop's blocks
│   ├── latch.rs      — induction step (nsw/nuw), back-edge, !llvm.loop at latch
│   ├── lower.rs      — the range lowering entry
│   ├── plan.rs       — the range loop's plan
│   └── compare.rs    — unpack_range_pattern + emit_range_compare (predicate table)
├── precheck.rs       — hoisted bounds prechecks (shared preheader trap)
├── bulk_bounds.rs    — the checked bounds of a bulk copy
├── bulk.rs           — ArrayFill / ArrayCopy / ArrayMove emission (memset / memcpy)
└── metadata.rs       — attach !llvm.loop at latch
```

There is no `lowering.rs` file. `HirLoopBuilder` lives in `builder.rs`.

## The common sequence

```text
pre-header ──► [prechecks: trap once, if stamped] ──► header
                                                        │
                    ┌───────── cond (true) ─────────────┤
                    ▼                                   │ false
                  body ──► [arena + FFI-string teardown]│
                    │                                   ▼
                  latch / update ──► header            exit ──► continuation
                    │
                    └── !llvm.loop on this branch (see loop-metadata.md)
```

Steps, in the order `HirLoopBuilder::build` runs them:

1. `init` lowers first (C-style `for` only), seeding the induction.
2. The hoisted prechecks are emitted into the preheader. A `do`-`while` jumps
   straight to its body; every other shape jumps to the header.
3. The header tests the condition, carrying the loop-continuation branch weight.
4. `lower_iteration` opens the body inside its loop context, lowers it, and pops
   the context on the error path too, before the `?` propagates.
5. On the fall-through edge the iteration releases its owned FFI strings and
   rewinds its arena scope, as `break` and `continue` do on their own edges.
6. The back-edge closes the iteration. The branch that carries `!llvm.loop` is
   the latch.
7. The builder leaves the exit block as the insertion point.

The loop context is pushed through `cg.push_loop_context`, which records the
four unwind floors `break` and `continue` read. See
[`scope-exit.md`](scope-exit.md).

## The unroll and vectorise directive

`vectorize_hint_from_directive` turns the sema-stamped `HirLoopMeta::unroll_directive` into the hint that `attach_loop_metadata` writes on the latch branch.

| `LoopUnrollDirective` | Hint |
|---|---|
| `Inherit` | none: LLVM decides |
| `Source(h)` | the `@vectorize` / `@unroll` hint as written |
| `Disable` | `UnrollDisable` |
| `Boost(n)` | `Unroll(n)` |
| `NoVectorize` | `Disable` |

## The header's compare carries a signedness, and it is a decision

A walk over a buffer the compiler itself sized reads its count `Unsigned`, since
an element count is never negative. The range form does so when sema stamped
`RangeSignedness::BothNonNeg` (`range/plan.rs`).

`alloc/array_free.rs`'s element walk is the deliberate exception. Its length
comes out of the **heap header**, not a register the compiler filled. A signed
compare ends the walk at once on a corrupted header. An unsigned one would read
the same bits as a huge count and walk off the end, freeing whatever follows.

## For-of-range induction — `nsw` / `nuw` step

`range/mod.rs` carries the induction variable `i` as a phi-driven SSA value
(`i = lo; while i < hi { body; i += 1; }`). There is no alloca, the shape
`mem2reg` would produce, so the `-O1` canonicalisation has nothing to promote.
The post-increment (`range/latch.rs`, `LatchOverflow`) reads the bound form and
the sema-stamped `range.signedness`.

An exclusive range in IR (signed, both bounds non-negative):

```llvm
header:
  %i = phi i32 [ %lo, %preheader ], [ %next, %latch ]
  %c = icmp ult i32 %i, %hi
  br i1 %c, label %body, label %exit
latch:
  %next = add nuw nsw i32 %i, 1
  br label %header
```

**Exclusive (`lo..hi`).** The header enters the body only with `i < hi`, so the
step lands on `hi` at most and is representable by construction. The step is one
`int_arith_flags` carrying:

| Counter | Range stamp | Step flags |
|---|---|---|
| signed | `BothNonNeg` | `NSW_NUW` |
| signed | `MixedSigned` | `NSW` |
| unsigned | `BothNonNeg` | `NUW` |
| unsigned | `MixedSigned` | `WRAPPING` |

A signed claim is the counter's own domain. An unsigned range that can start
negative (`for i of -5..5`) steps through `-1 → 0` (`add 0xFFFF_FFFF, 1`). An
unsigned wrap that `nuw` would poison on the header branch is therefore not
claimed.

**Inclusive (`lo..=hi`).** The last step leaves `hi`, and `hi` may be the type's
last value. A wrap flag there is poison, and the header's `i <= hi` is a
tautology once the value has wrapped. So the step is a plain `add` with no flags,
followed by `loop.i.wrap = icmp {ult|slt} next, i` and a `cond_br` that leaves the
loop when the step wrapped. That exit is what makes `..=INT_MAX` terminate.

**Inclusive with a bound sema proved in-type.** `hir_analyses::trip_count` stamps `HirLoopMeta::inclusive_step` (`InclusiveStep`, written by `InclusiveStep::for_range`) on a `for-of` whose `hi` is an integer literal strictly below the counter type's last value.

`RangeLoopPlan::inclusive_step` carries it, and `LatchOverflow::of` answers `Fits` for it: the latch is the exclusive one, with the flags of the table above and an unconditional back-edge. A runtime `hi`, a literal equal to the type's last value and the default `MayLeaveCounterType` keep the guarded shape.

The stamp
describes the bound as the pass saw it, so a pass that replaces `hi` after
`trip_count` must reset it.

**The header compare** is `IntCmp::ordered(rel, signedness)`, with the signedness
from `RangeCompare::reading_of` and the relation from the bound's inclusivity:

| inclusive | `RangeSignedness` | predicate |
|---|---|---|
| `false` | `BothNonNeg` | `ULT` |
| `false` | `MixedSigned` | `SLT` |
| `true` | `BothNonNeg` | `ULE` |
| `true` | `MixedSigned` | `SLE` |

The step's signedness and the header test's signedness stay in lock-step. A
negative-capable range uses the signed compare and drops `nuw` on the step.

## Hoisted bounds prechecks — `precheck.rs`

`hir_analyses::loops::loop_bounds_hoist` stamps one `HirBoundsPrecheck` per access
group, on the outermost loop of the nest the group spans. It flips the group's
guards to `Elided`, so a covered read becomes its unchecked form.
`precheck::emit_bounds_prechecks` transcribes each stamp into the **preheader**.

Two callers reach it: `HirLoopBuilder::build` for `while` and `for` (never `do`-`while`), and
`for_of_range`. A C-style `for` also carries the prechecks that
`hir_passes::auto_vectorize` writes on its vector main loop. The builder emits
those after `init` has seeded the induction. Codegen makes no shape decision. It
reads the stamped fields (CONV-001).

A precheck names the nest's levels (`first`, `limit`, `step`, `stride`), the
group's index on the first iteration of every level (`base`), the window of
offsets past it, the extent one access spans, and the width to form the span in.
Codegen forms, in that width:

```text
T_l − 1 = (limit_l − first_l − 1) / step_l          (unsigned: limit > first here)
min     = base + window.lo + Σ_{stride<0} stride_l · (T_l − 1)
max     = base + window.hi + Σ_{stride>0} stride_l · (T_l − 1)
```

It traps unless `min ≥ 0` and `max + extent ≤ length`. When sema stamped an
`index_limit` for an index computed in a narrow width, it also traps unless
`max + 1 ≤ index_limit`. The report passes the offending extreme, truncated to
the runtime's width, against the length.

Every operand is widened by its own type's signedness, so the compares are signed
on exact integers.

Sema bounds the strides, the window and the depth so no sum
leaves `i128` (`axle_sema_kernel::induction::span::admit`). It stamps `i64`
instead when the operands are narrow enough that no sum can pass `2^63`
(`span::span_width`). That is the common case, an `i32` index with small strides,
which costs one register per value instead of two.

All of it sits behind the non-vacuity test `first_l < limit_l` for every level, in blocks `idx.nonvacuous` and `idx.nonvacuous.join`. A nest one of whose levels runs no iteration runs none of the group's accesses. A precheck that ran anyway would trap where no guard ever fired.

`base` and the length are evaluated inside the test. The obligations are in [`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md).

## Loop contexts

Both the `while` builder and the range lowering register their targets through `cg.push_loop_context(continue_target, exit_bb, arena_mark, arena_finalizer_mark)` (`ctx/cleanup_chain.rs`). `break` and `continue` therefore resolve the same way in both paths. Every entry owes a matching pop, the error path included.

A frame left behind by a failed body is the next function unwinding against a loop that is not its own.

## Reading the code

| Question | Where |
|---|---|
| Which blocks and which branch does a shape get? | `loops/builder.rs`, `HirLoopBuilder::build` |
| What does an iteration owe at its end? | `loops/emit.rs`, `lower_iteration` |
| What is the induction step's flags? | `loops/range/latch.rs` |
| What is the header predicate? | `loops/range/compare.rs`, `RangeCompare::reading_of` |
| What does a precheck trap on? | `loops/precheck.rs`, `emit_precheck` |
| What is the loop's span width? | `axle_sema_kernel::induction::span::span_width` |

Guard: `crates/6-tools/axle_cli/tests/integration/inclusive_range_latch_ir.rs` and the tests of `loops/range/latch.rs`.

## See also

- [`control-flow.md`](control-flow.md) — the other control-flow shapes
- [`scope-exit.md`](scope-exit.md) — the `break`, `continue` and return edges a loop body emits
- [`bulk-idioms.md`](bulk-idioms.md) — the loops that are replaced by one memset or memcpy
- [`loop-metadata.md`](loop-metadata.md) — the `!llvm.loop` property node on the latch
- [`memory/addressing.md`](memory/addressing.md) — the index GEP the prechecks protect
- [`../../sema/transforms/array-idioms.md`](../../sema/transforms/array-idioms.md) — the idiom recognition
- [`../../sema/analyses/shape.md`](../../sema/analyses/shape.md) — `loop_shape`
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — master index of stamped facts

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Walks written by codegen take no `!llvm.loop` property | the walks open a `CountedLoop`, which has no hint slot | see [`loop-metadata.md`](loop-metadata.md#limits--uncabled) |
| An inclusive range with a non-literal `hi` pays a wrap compare and branch per iteration | the step cannot carry `nsw` or `nuw` when `hi` may be the type's last value | a relational or interval proof of `hi < TYPE_MAX`, stamped through `InclusiveStep` |
