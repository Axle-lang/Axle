# Bulk idioms — a loop that became one memset or memcpy

**What.** How `ArrayFill`, `ArrayCopy` and `ArrayMove` statements lower to `@llvm.memset`, `@llvm.memcpy` and `memmove`: the loop sema recognised is replaced by one bulk call.

**Why.** A fill or copy loop pays a branch and an index per element. The bulk call pays once. The rewrite is only sound when every operand of the original loop is evaluated exactly once and the bounds the loop would have checked are still checked, so codegen gives each operand one door.

**How.** Sema's `hir_passes::array_idioms` recognises the pattern and stamps the shape. `loops/idiom.rs` reads the stamps and emits the call. `loops/bulk_bounds.rs` emits the checked range of a copy.

## Who decides what

| Statement | Stamped by sema | Codegen emission |
|---|---|---|
| `ArrayFill` | `fill_byte: FillByte` | `@llvm.memset`, with a constant or a runtime byte |
| `ArrayCopy` | `lower_mode: ArrayBulkMode`, `bounds: BulkBounds` | `@llvm.memcpy.inline` or `@llvm.memcpy`, after the checked range |
| `ArrayMove` | the shift shape | `memmove` over one buffer at two offsets |

Codegen inspects no source shape. It reads the variant and the stamp.

## Fill bytes

| `FillByte` | Lowering |
|---|---|
| `Const(b)` | a constant `i8` passed to the memset |
| `Runtime(expr)` | reserved for a single-byte element. `expr` is lowered once and normalised to an `i8`: a `bool` zero-extends, an `i8` is used as it is |

## Copy modes

| `ArrayBulkMode` | Emission |
|---|---|
| `Inline { bytes }` | `@llvm.memcpy.inline` with a fixed load and store sequence |
| `RuntimeIntrinsic` | `@llvm.memcpy`, the form left to LLVM's heuristics |

Sema chooses `Inline` when the total byte count is a literal in
`1..=MEMCPY_INLINE_MAX_BYTES` (`axle_common::limits`). Codegen does not compare
the count to that constant: it reads the mode.

## Every operand is lowered exactly once

The rewrite replaces a loop whose header evaluated `lo`, `hi` and the receiver
once with one bulk call. Each operand therefore has one door, and a second door
would pay twice for the same expression.

| Operand | The one door | What a second evaluation costs |
|---|---|---|
| `range.lo`, `range.hi` | `lower_range_bounds` | a repeated side effect, and a length that can disagree with the buffer's own size |
| the receiver | `mem::index::receiver::receiver_base_ptr` | a repeated side effect, and a second refusal that replaces the first |

`lower_range_bounds` widens each bound by its own type's signedness, computes
`hi - lo` (plus one for an inclusive range), and clamps the result to
`max(count, 0)`. A reversed dynamic range (`hi < lo`) ran the original loop zero
times. As a length, a negative `i64` is a span of about `2^63` elements, so the
clamp is what keeps the zero-iteration reading. Sema's `array_idioms` proves that
a span fits the buffer but does not gate the runtime case.

`scale_extent` turns the element pair into a byte view. It folds to constants only
when the start is non-negative and the count is strictly positive, because a
reversed literal range would fold to a huge unsigned memset. Otherwise it emits
real multiplies. `ArrayMove` scales the same pair twice, once per side, since its
source and destination are one buffer at two offsets.

## The checked range of a copy

A copy stamped `BulkBounds::Checked { dst_len, src_len }` tests its range before
it copies (`bulk_bounds::trap_outside`). The test is:

```
copies  = count > 0
below   = lo < 0
past_d  = count > dst_len - lo
past_s  = count > src_len - lo
bad     = copies && (below || past_d || past_s)     ; trap when true
```

`lo + count` is never formed, so the test cannot wrap. The reported index is the
one the loop would have stopped at, measured against the shorter length. When
only one side has a known length, the unknown side takes the known one, so one
expression tests both. When neither side has one, nothing is emitted.

## The memcpy, step by step

```
arr[lo..hi] = src[lo..hi]        (recognised by sema, one statement)
   │
   ├─ resolve dst and src buffer pointers    (each once)
   ├─ lower_range_bounds → (lo, count)       (each bound once, count clamped)
   ├─ checked? → trap_outside(lo, count)     (skipped when count == 0)
   ├─ same SSA buffer? → nothing             (llvm.memcpy over overlap is UB)
   ├─ scale_extent → (start_bytes, total_bytes)
   └─ ArrayBulkMode:
        Inline { bytes }  → memcpy.inline (align from the element type)
        RuntimeIntrinsic  → memcpy(dst+start, src+start, total)
```

The alignment comes from the element's ABI alignment. Both buffers carry the same
element type, so one proof covers both.

## Reading the code

| Question | Where |
|---|---|
| Which statement lowers to which call | `loops/idiom.rs`, `emit_memcpy_for_range` and the fill path |
| Where a bound is evaluated | `lower_range_bounds`, `scale_extent` in `loops/idiom.rs` |
| The checked range | `loops/bulk_bounds.rs`, `trap_outside` |
| The inline threshold | `axle_common::limits::MEMCPY_INLINE_MAX_BYTES` |

## See also

- [`loops.md`](loops.md) — the loop shapes the idiom replaces
- [`memory/array-layout.md`](memory/array-layout.md) — the element size and alignment every extent is a view of
- [`../../sema/transforms/array-idioms.md`](../../sema/transforms/array-idioms.md) — the recognition and the stamps
- [`../optimization/overview.md`](../optimization/overview.md) — the LLVM intrinsic emitters the bulk calls use

## Limits / Uncabled

None recorded on this page.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| memcpy steps: "checked? → `trap_outside(lo, count)` (skipped when count == 0)" | `trap_outside` is emitted for every checked copy; a zero count makes its `copies` term false, so nothing fires, but the emit is not skipped | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/loops/bulk_bounds.rs`, `trap_outside`; `crates/3-codegen/axle_codegen/src/hir_codegen/loops/idiom.rs`, `emit_memcpy_for_range` |
