# Bulk idioms — a loop that became one memset or memcpy

**What.** How the `ArrayFill`, `ArrayCopy` and `ArrayMove` statements lower to `@llvm.memset`, `@llvm.memcpy` and `@llvm.memmove`.

**Why.** A fill or copy loop pays a branch and an index per element, and the bulk call pays once. It is sound only when every operand of the loop is evaluated once and no out-of-range access the loop would have stopped goes unchecked.

**How to read it.** Sema recognises the loop and stamps the statement ([`array-idioms.md`](../../sema/transforms/array-idioms.md)); codegen reads the stamps and never inspects a loop body.

## In the code

Codegen files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Recognise the loop (sema) | `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/array_idioms/` | `recognise.rs` |
| Pick the copy mode (sema) | `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/array_idioms/recognise.rs` | `pick_bulk_mode` |
| Lower the statement | `loops/bulk.rs` | `lower_array_fill`, `lower_array_copy`, `lower_array_move` |
| Trap a checked copy | `loops/bulk_bounds.rs` | `trap_outside` |
| Emit and drop the value caches | `ctx/llvm_helpers.rs` | `memset_buffer`, `memcpy_buffer`, `memmove_buffer` |
| Raw intrinsic | `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/mem/memory.rs` | `memset`, `memcpy`, `memmove` |

## Which statement becomes which call

| Statement | Source shape | Stamps read | Emission |
|---|---|---|---|
| `ArrayFill` | `dst[i] = v` | `fill_byte` | `@llvm.memset` |
| `ArrayCopy` | `dst[i] = src[i]`, distinct buffers | `lower_mode`, `bounds` | `@llvm.memcpy.inline` or `@llvm.memcpy` |
| `ArrayMove` | `a[i + d] = a[i + s]`, `d < s`, one buffer | `dst_offset`, `src_offset` | `@llvm.memmove` |

`d < s` is the direction in which the loop's sequential order equals a `memmove`.

### The fill byte

| `FillByte` | Operand |
|---|---|
| `Const(b)` | a constant `i8` |
| `Runtime(expr)` | single-byte elements only: `expr` lowered once, a `bool` zero-extended, an `i8` as it is |

### The copy mode

| `ArrayBulkMode` | Emission |
|---|---|
| `Inline { bytes }` | `@llvm.memcpy.inline`, a fixed load and store sequence |
| `RuntimeIntrinsic` | `@llvm.memcpy`, the form left to LLVM |

Sema picks `Inline` only when **both bounds are literals**, the element size is known and the byte total is in `1..=MEMCPY_INLINE_MAX_BYTES` (`axle_common::limits`). Codegen does not compare the count to that constant.

## The steps of a copy

```text
 ArrayCopy
   │
   ├─ 1. element size and ABI alignment          one proof covers both buffers
   ├─ 2. dst and src buffer pointers             mem::receiver_base_ptr, once each
   ├─ 3. lower_range_bounds ──► (lo, count)      each bound once, count clamped
   ├─ 4. bounds == Checked ──► trap_outside      may stop the program
   ├─ 5. same SSA pointer  ──► return            overlapping memcpy is undefined
   ├─ 6. scale_extent ──► (start bytes, total bytes)
   └─ 7. Inline ──► memcpy.inline   |   RuntimeIntrinsic ──► memcpy
```

Step 4 runs before step 5, so a copy onto its own buffer still traps on an out-of-range span.

A fill runs steps 1, 2 (one buffer), 3 and 6, then `memset`. A move runs 1, 2, 3, offsets each side by its own constant, then `memmove`.

A runtime-bounded fill therefore looks like this (value names illustrative):

```llvm
%count = sub i64 %hi, %lo
%nonneg = icmp sge i64 %count, 0
%n = select i1 %nonneg, i64 %count, i64 0
%start = mul i64 %lo, 4
%total = mul i64 %n, 4
%dst = getelementptr inbounds i8, ptr %arr, i64 %start
call void @llvm.memset.p0.i64(ptr align 4 %dst, i8 0, i64 %total, i1 false)
```

A literal range folds `%start` and `%total` to constants, and a zero start emits no `getelementptr`.

## Every operand is lowered exactly once

The loop header evaluated `lo`, `hi` and the receiver once, so each has **one door**.

| Operand | The door | What a second evaluation costs |
|---|---|---|
| `range.lo`, `range.hi` | `lower_range_bounds` | a repeated side effect, and a length that disagrees with the buffer |
| the receiver | `mem::receiver_base_ptr` | a repeated side effect, and a second refusal replacing the first |

`lower_range_bounds` does three things:

1. widens each bound by its own type's signedness;
2. computes `hi - lo`, plus one for an inclusive range;
3. clamps to `max(count, 0)`.

The clamp matters because a reversed range (`hi < lo`) ran the loop zero times, while a negative `i64` length reads as a multi-exabyte span. Sema does not gate the runtime-bounds case.

`scale_extent` folds to constants only for a non-negative start and a strictly positive count, so a reversed literal range never folds to a huge unsigned `memset`.

## The checked range of a copy

A copy stamped `BulkBounds::Checked { dst_len, src_len }` tests the whole span before it copies:

```text
copies  = count > 0
below   = lo < 0
past_d  = count > dst_len - lo
past_s  = count > src_len - lo
bad     = copies && (below || past_d || past_s)     ; trap when true
```

- `lo + count` is never formed, so the test cannot wrap.
- The reported index is the one the loop would have stopped at, against the shorter length.
- A side whose length source is `Unknown` had no guard in the loop: it takes the other side's length.
- With both sides unknown, nothing is emitted.

A copy stamped `Proven` emits no check. A fill and a move carry no check at all: sema rewrites them only when the span fits the buffer, and otherwise keeps the guarded scalar loop.

Guard: `crates/3-codegen/axle_codegen_lowering/src/loops/bulk_bounds_tests.rs`, and the tests module of `loops/bulk.rs`.

## Limits / Uncabled

None recorded on this page.

## See also

- [`loops.md`](loops.md) — the loop shapes the idiom replaces
- [`memory/array-layout.md`](memory/array-layout.md) — element size and alignment
- [`../../sema/transforms/array-idioms.md`](../../sema/transforms/array-idioms.md) — the recognition and the stamps
- [`../optimization/overview.md`](../optimization/overview.md) — the LLVM intrinsic emitters
