# Loop lowering — `HirLoopBuilder` + idiom recognition + metadata

**What.** How `while`, `do`-`while` and `for` loops become header, body, latch and exit blocks, plus the array idioms (fill, copy) that replace a loop with a bulk call.

**Why.** A loop is where a missed fact costs most: an unsigned counter read as signed, or a bounds check left inside the loop, is paid on every iteration. Each loop shape reads its facts from sema and states them once.

**How.** `HirLoopBuilder` builds the blocks for `while` and `do`-`while`, and `loops/range/` builds the range form with a header phi. Metadata goes on the latch branch only.

`hir_codegen/loops/` — unified lowering for `while` / `do-while` / `for`. The three share `HirLoopBuilder` keyed on `LoopShape`.

## Architecture

```
loops/
├── mod.rs            — HirLoopBuilder's surface + the LoopShape enum
├── emit.rs           — the phases that surface runs: which blocks exist, what the
│                       header tests, what an iteration owes at its end, which
│                       branch carries !llvm.loop
├── range/            — for-of-range specialised
│   ├── mod.rs        — for_of_range: phi-driven induction (header φ)
│   ├── blocks.rs     — the range loop's blocks
│   ├── body.rs       — the range loop's body
│   ├── latch.rs      — induction step (nsw/nuw), back-edge, !llvm.loop at latch
│   ├── lower.rs      — the range lowering entry
│   ├── plan.rs       — the range loop's plan
│   └── compare.rs    — unpack_range_pattern + emit_range_compare (predicate table)
├── precheck.rs       — hoisted bounds prechecks (shared preheader trap)
├── bulk_bounds.rs    — the checked bounds of a bulk copy or fill
├── idiom.rs          — ArrayFill / ArrayCopy emission (memset / memcpy)
└── metadata.rs       — attach !llvm.loop at latch
```

A loop codegen writes for itself — an array fill, a spread copy, a free walk,
the join's result narrowing — does not go through `HirLoopBuilder` at all: it
opens the kernel's `CountedLoop` region over an entry slot the caller supplies,
reads the induction variable off `walk.iv()`, and closes it.
`CountedLoopLabels` names the five blocks and two values the region mints:
`header`, `body`, `latch`, `exit`, `iv`, `compare`, `next`.

Where the slot lives is codegen's rule, not the region's: the caller allocates
it through `cg.entry_slot` so a walk inside a user loop does not re-allocate a
stack slot per iteration, and the region zeroes it on entry.

**The header's compare carries a `Signedness`, and it is a decision.** A walk
over a buffer the compiler itself sized reads its count `Unsigned`: an element
count is never negative. The range form does so when sema stamped
`RangeSignedness::BothNonNeg` (`range/plan.rs`). `alloc/array_free.rs`'s
element walk is the exception and says so in its own comment: its length comes
out of the **heap header** rather than a register the compiler filled, so a
signed compare ends the walk at once on a corrupted header, where an unsigned
one would read the same bits as a huge count and walk off the end freeing
whatever follows.

## Hoisted bounds prechecks — `precheck.rs`

`hir_analyses::loop_bounds_hoist` stamps one `HirBoundsPrecheck` per access
group on the outermost loop of the nest the group spans, and flips the group's
guards to `Elided` (a covered word read becomes its unchecked builtin).
`precheck::emit_bounds_prechecks` transcribes each into the **preheader**. It is
called by both `HirLoopBuilder::build` (while / for) and `for_of_range`. A C-style
`for` also carries the prechecks `hir_passes::auto_vectorize` writes on its vector
main loop — one level from the span's literal start, stride one — and the builder
emits them after the loop's `init` has seeded the induction. Codegen makes no
shape decision — it reads the stamped fields (CONV-001).

A precheck names the nest's levels (`first`, `limit`, `step`, `stride`), the
group's index on the first iteration of every level (`base`), the window of
offsets past it, the extent one access spans and the width to form the span
in (`width`). Codegen forms, in that width:

```text
T_l − 1 = (limit_l − first_l − 1) / step_l          (unsigned: limit > first here)
min     = base + window.lo + Σ_{stride<0} stride_l · (T_l − 1)
max     = base + window.hi + Σ_{stride>0} stride_l · (T_l − 1)
```

and traps unless `min ≥ 0`, `max + extent ≤ length` and — when sema stamped an
`index_limit` for an index computed in a narrow width — `max + 1 ≤ index_limit`.
Every operand is widened by its own type's signedness, so the compares are
signed on exact integers; sema bounds the strides, the window and the depth so
no sum leaves `i128` (`axle_sema_kernel::induction::span::admit`), and stamps
`i64` instead when the operands are narrow enough that no sum can pass `2^63`
(`span::span_width`) — the common case, an `i32` index with small strides,
which then costs one register per value instead of two (`precheck_width_ir`).
The report
passes the offending extreme, truncated to the runtime's width, against the
length.

All of it sits behind the non-vacuity test `first_l < limit_l` for every level,
in blocks `idx.nonvacuous` / `idx.nonvacuous.join`: a nest one of whose levels
runs no iteration runs none of the group's accesses, and a precheck that ran
anyway would trap where no guard ever fired. `base` and the length are
evaluated inside it. The obligations are
[`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md).

There is no `lowering.rs` file — `HirLoopBuilder` lives in `mod.rs`.
Both the while/do-while builder (`mod.rs`) and the range lowering
(`range/mod.rs`) register their loop targets through the shared
`cg.push_loop_context(continue_target, exit_bb, arena_mark, arena_finalizer_mark)`
(`ctx/cleanup_chain.rs`), so `break` / `continue` and the two per-iteration
arena marks resolve the same way in both paths.

Both paths push through one function, `loops/emit.rs::lower_iteration`, which
owes the matching `pop_loop` on the error path too: it captures `lower_block`'s
result, pops, and only then applies `?`. `loops/range/body.rs` is a thin caller
that maps the plan's two arena flags onto it. A frame left behind by a failed body is the next
function unwinding against a loop that is not its own.

## For-of-range induction — `nsw` / `nuw` step

`range/mod.rs` carries the induction variable `i` as a phi-driven SSA
value (`i = lo; while i < hi { body; i += 1; }`) — no alloca, the shape
`mem2reg` would produce, so the `-O1` canonicalisation has nothing to
promote. The post-increment (`range/latch.rs`, `LatchOverflow`) reads the
bound form and the sema-stamped `range.signedness`:

- **Exclusive** (`lo..hi`) — the header enters the body only with `i < hi`, so
  the step lands on `hi` at most and is representable by construction: one
  `int_arith_flags` (`FlaggedOp::Add`) carrying `IntWrapFlags::NSW_NUW` when the
  counter is signed **and** sema stamped `RangeSignedness::BothNonNeg`, `NSW`
  when only the signedness holds, `NUW` when only the stamp, and `WRAPPING`
  otherwise. A signed claim is the counter's own domain; an unsigned range that
  can start negative (`for i of -5..5`) steps through `-1 → 0` (`add 0xFFFF_FFFF,
  1`), an unsigned wrap `nuw` would poison on the header branch.
- **Inclusive** (`lo..=hi`) — the last step leaves `hi`, and `hi` may be the
  type's last value: a wrap flag there is poison, and the header's `i <= hi`
  is then a tautology once the value has wrapped. So the step is a plain `add`
  with no flags, followed by `loop.i.wrap = icmp {ult|slt} next, i` and a
  `cond_br` that leaves the loop when the step wrapped. A step that left the
  counter's domain exits instead of re-entering a header that can no longer
  fail — which is also what makes `..=INT_MAX` terminate.

The comparison predicate (`compare.rs::emit_range_compare`) reads the same
stamp. It is read into the two answers once each —
`RangeCompare::reading_of` (a `Signedness` carried on `RangeCompare`) and
`LatchOverflow` — and the compare is `IntCmp::ordered(rel, signedness)`,
the relation coming from the bound's inclusivity:

| inclusive | `RangeSignedness` | predicate |
|---|---|---|
| `false` | `BothNonNeg`  | `ULT` |
| `false` | `MixedSigned` | `SLT` |
| `true`  | `BothNonNeg`  | `ULE` |
| `true`  | `MixedSigned` | `SLE` |

So the step's signedness and the header test's signedness stay in
lock-step: a negative-capable range uses signed compare **and** drops
`nuw` on the step. The loop-continuation branch weight is attached to
the header conditional branch.

## `HirLoopBuilder`

`HirLoopBuilder::build` emits one loop shape. The blocks and the one branch
that carries `!llvm.loop` are:

```
pre-header ──► header ──cond──► body ──► latch ──► header   (back-edge, !llvm.loop)
                  │
                  └── false ──► exit ──► continuation
```

Common pattern:
1. Create header / body / exit BBs
2. Emit the `cond` at header
3. Emit the body via `stmt::dispatcher`
4. Emit the latch branch (back-edge to header)
5. Attach `!llvm.loop` metadata at latch
6. Position at exit for continuation

## Idiom emission

`loops/idiom.rs` lowers `HirStmtKind::ArrayFill` and `HirStmtKind::ArrayCopy`
to `@llvm.memset` / `@llvm.memcpy`. Sema's `hir_passes::array_idioms`
recognised the source-level pattern (from a `for-of` or a normalised
C-style `for`) and pre-stamped both the settled memset byte
(`HirArrayFillStmt.fill_byte: FillByte`) and the lowering shape
(`HirArrayCopyStmt.lower_mode: ArrayBulkMode`). Codegen reads the variant
and emits — no shape inspection at lowering time.

`FillByte::Const(b)` passes a constant `i8` to the memset;
`FillByte::Runtime(expr)` — reserved for a single-byte element — lowers
`expr` once and normalises it to the `i8` memset operand (a `bool`/`i1`
zero-extends, an `i8` is used as-is).

`ArrayBulkMode::Inline { bytes }` routes through `@llvm.memcpy.inline`
for small constant byte counts ; `RuntimeIntrinsic` falls back to
`@llvm.memcpy`. The cutoff lives in `axle_common::limits::MEMCPY_INLINE_MAX_BYTES`.

A copy stamped `BulkBounds::Checked` checks its range before copying
(`loops/bulk_bounds.rs`, `trap_outside`): nothing when the count is
zero, else a trap when `lo < 0` or the count passes either length from `lo`
(`count > len − lo`, so `lo + count` is never formed). It reports the index the
loop would have stopped at against the shorter length. The bounds are the ones
`lower_range_bounds` lowered once, the same values the copy then uses.

### Every operand is lowered exactly once

The rewrite replaces a loop whose header evaluated `lo`, `hi` and the receiver
**once** with a bulk call whose operands are a base pointer and a byte count.
So each of the three has one door, and a lowerer that opened a second one would
be paying twice for the same expression:

| operand | the one door | what a second evaluation costs |
|---|---|---|
| `range.lo` / `range.hi` | `lower_range_bounds` | a repeated side effect, and a length that can disagree with the one the buffer was sized from — the `@llvm.memset` / `@llvm.memcpy` argument |
| the receiver | `mem::receiver_base_ptr` | a repeated side effect, and a second refusal replacing the first: the resolver lowers before it can refuse, so its error is propagated rather than retried |

`scale_extent` is the byte view of the first row and nothing more: it
takes the element pair from `lower_range_bounds` and scales it, const-folding
when the start, the count and the element width are all known. `ArrayMove` takes
the same pair and scales it twice, once per side, because its `dst` and `src`
are the same buffer at two offsets.

The count is clamped to `max(count, 0)` inside that one door. A reversed dynamic
range (`hi < lo`) ran the original loop zero times; as an `i64` length a negative
count is a multi-exabyte unsigned span, so the clamp is what keeps the
zero-iteration reading — sema's `array_idioms` proves the span fits the buffer
but does not gate the runtime-bounds case.

## Per-loop metadata

`HirLoopMeta::unroll_directive` carries the sema-stamped `LoopUnrollDirective`
(`@vectorize` / `@unroll` user annotation combined with the heuristic detectors
`hir_analyses::loop_unroll` runs: small-trip + nested, non-affine indexed read,
strided scatter). Codegen maps it to a `VectorizeHint` and
`metadata::attach_loop_metadata` writes the property node at the latch:

| `VectorizeHint` | `!llvm.loop` property |
|---|---|
| `Enable` | `llvm.loop.vectorize.enable` `true` |
| `Disable` | `llvm.loop.vectorize.enable` `false`, and `llvm.loop.unroll.followup_remainder` repeating it |
| `Width(n)` | `llvm.loop.vectorize.enable` `true` and `llvm.loop.vectorize.width` |
| `Unroll(n)` | `llvm.loop.unroll.count` |
| `UnrollDisable` | `llvm.loop.unroll.disable` (tag only) |

**Why `Disable` repeats itself for the remainder.** Runtime unrolling gives the
loop it leaves for the leftover iterations a fresh loop id holding only
`unroll.disable`, so `vectorize.enable = false` does not follow. The `-O3`
pipeline ends with a second `loop-vectorize`, which then vectorises that
remainder: a loop kept scalar (`short_trip`, `@vectorize(disable)`) would come
out with a `<4 x i32>` epilogue. `followup_remainder` carries the property over.

**Attached at the latch branch**, never at the body.

Codegen transcribes the stamp and nothing else: a loop sema leaves on
`Inherit` carries no `unroll.count`. The raised random-access factor is
withheld by sema from large or call-holding bodies, so code size is decided
there, not at the latch.

## See also

- [`control-flow.md`](control-flow.md)
- [`memory.md`](memory.md) — `ArrayBulkMode` + `HirIndexExpr.idx_signedness`
- [`../../sema/transforms/array-idioms.md`](../../sema/transforms/array-idioms.md)
- [`../../sema/analyses/shape.md`](../../sema/analyses/shape.md) — `loop_shape`
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — master index and routing table for all stamped facts

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `LoopUnrollDirective::Inherit` loops carry no `!llvm.loop` property | by design: `loops/mod.rs` maps `Inherit` to no hint, so the loop gets the LLVM default | the `loop_unroll` heuristics in `hir_analyses::loop_unroll` decide the directive; codegen does not change |
| `HirLoopBuilder` shapes and `CountedLoop` walks | the walks written by codegen (array free, join narrowing, fills) open a `CountedLoop` and take no `!llvm.loop` metadata | a `VectorizeHint` on the kernel's `CountedLoop` latch, if a compiler-written walk ever needs one |
