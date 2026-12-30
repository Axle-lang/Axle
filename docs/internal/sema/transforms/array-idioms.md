# Array idioms — fill → memset, copy → memcpy, shift → memmove

**What.** Recognises canonical fill, copy and same-array shift loops and rewrites
them as `HirStmtKind::ArrayFill` / `ArrayCopy` / `ArrayMove`. Codegen lowers them
to `@llvm.memset` / `@llvm.memcpy` / `@llvm.memmove`.

**Why.** One bulk operation replaces an element-by-element loop.

**How to read it.** Loop forms, fission, then the gates. Module:
`hir_passes/idioms/array_idioms/`.

| File | Role |
|---|---|
| `mod.rs` | entry, `for-of` rewrite |
| `for_loop.rs` | C-style loop normalisation |
| `recognise.rs` | body matcher |
| `fission.rs` | multi-statement peel |
| `array_move.rs` | same-array shift |
| `alias.rs` | overlap reasoning |
| `calloc_elision.rs` | fill / allocation reconciliation |

**When it runs.** It is the `array_idioms` row of
`hir_passes/transforms_schedule/pre_check.rs`, gated by the `peephole` toggle
and tiered `Lower`.

```text
pre-check:   const_fold ─► peephole ─► abs_idiom ─► array_idioms ─► … type check …
                                                        │
                                                        │ for i of lo..hi / counted for
                                                        ▼
                            move? ─► copy? ─► fill? ─► (else) fission ─► loop kept
post-check:  … ─► unzeroed_alloc (sees only the loops still standing)
```

It runs before `unzeroed_alloc`, which is a post-check row. A fill loop rewritten to an `ArrayFill` is not a `ForOf`,
so `unzeroed_alloc` cannot recognise the exhaustive write it looks for.
This pass therefore settles that buffer's calloc itself, in the same step (see
[Reconciling the fill with the allocation](#reconciling-the-fill-with-the-allocation)).

Every gate reads **towards declining**: a loop left un-recognised runs element by element and is always correct, where a bulk op minted over a shape outside the gates is undefined behaviour — an overlapping `memcpy`, a partial fill over raw heap bytes, a `memmove` addressing outside the buffer.

## Both loop forms feed one matcher

The `for i of lo..hi` and the C-style `for (i = lo; i < hi; i++)` are normalised to the **same** `(LocalId, HirRangeBinary)` couple before recognition, so both fill / copy the same way:

- `recognise.rs::recognise_fill_or_copy(induction, range, body, …)` is the shared body matcher for a single-statement body — it never inspects a loop header, only the `arr[i] = …` body over a given induction + range. It delegates to `recognise.rs::recognise_assign`, the lower-level matcher over one already-extracted `Assign` expression.
- `mod.rs::try_rewrite_for_of` extracts the couple straight from the `ForOf` range.
- `for_loop.rs::try_rewrite_for_loop` normalises a counted C-style loop: `init` gives `(i, lo)`, `cond` (`i < hi` / `i <= hi`, induction on the left) gives `(hi, inclusive)`, and `update` must be a **unit ascending** step (`i++`, `i += 1`, `i = i + 1`). The body must write `i` nowhere. Descending / non-order compares, non-unit steps, and bounds that read the induction variable (non-hoistable) leave the `ForLoop` untouched.

## Multi-statement loop-body fission

A single-statement body reaches `recognise_fill_or_copy` directly. A multi-statement body goes through `fission.rs::try_peel` for both loop forms.

`try_peel` locates the idiom statement (via `recognise_assign`) and validates "other" statements against a narrow whitelist:

- `let x = <pure arith leaf>` or an uninitialised `let x;`
- Plain local assignment / compound-assignment / increment built from `HirExpr::is_pure_arith_leaf`
- **No** memory read, call, allocation, `if`, nested loop, `break`, `continue`, `return`, `throw`

Write targets are additionally checked against **every local the peeled op or the loop header reads**:

- the induction variable and the buffer-root locals, so no "other" statement re-points the counter or the array;
- the range bound: both the loop and the bulk op read the end once, at entry, but the pass sees the bound as the header names it and does not order a sibling write against that read, so `n = n - 1` beside `dst[i] = src[i]` is declined rather than proven to leave the trip count alone;
- the fill value: `a[i] = v; v = v + 1` is a gradient in the source loop and one repeated value in a `memset`.

**Soundness.** By construction:

- "Other" statements cannot observe or corrupt the peeled buffer (no memory read in whitelist).
- The residual loop cannot exit early (nothing in whitelist can call, branch, or throw).
- No whitelisted statement writes a local the residual header or the peeled op evaluates (the write-target check above), so the loop visits the same `N` iterations and the bulk op writes the same values the source loop would have.
- It always completes the same `N` iterations the original loop would have.

Therefore the peeled bulk op's position relative to the residual loop is irrelevant, making unconditional emission sound even ahead of a loop that might otherwise stop short.

On success two statements replace the original loop: the peeled `ArrayFill` / `ArrayCopy`, then a residual loop of the same kind and range, body shrunk to the other statements. Ambiguous shapes — zero or more than one statement matching the idiom shape — are conservatively left as a plain loop, as is any body where an other-statement fails the whitelist.

## Fill pattern

```axle
for (i of 0..N) {
    arr[i] = value;
}
```
→ `HirStmtKind::ArrayFill(HirArrayFillStmt { dst, elem_ty, range, value, fill_byte })`

Codegen emits:
```llvm
call void @llvm.memset.p0.i64(ptr arr, i8 byte, i64 N * sizeof(T), i1 false)
```

`fill_byte : FillByte` is the settled memset byte codegen reads (CONV-001):

- **`FillByte::Const(b)`** — `value`'s storage bytes are a proven tiling of one constant byte (`extract_fill_byte`), passed as a constant `i8`.
- **`FillByte::Runtime(expr)`** — a **single-byte element** (`storage_byte_size == 1`, i.e. `i8` / `bool`) filled with a **loop-invariant, side-effect-free** value (a pure arithmetic leaf over locals / params / literals that does not read the induction variable). Codegen evaluates `expr` once and feeds it as the runtime `i8` memset operand. A multi-byte element can't be filled from one runtime byte, so it never reaches this variant.

**Conditions**:
- the byte is settled as above (`FillByte::Const` or a single-byte `FillByte::Runtime`).
- the range lies inside the buffer's proven static element count
  (`statically_within` over `proven_buffer_count`). A range the buffer cannot
  be proven to hold keeps the guarded loop, so a fill never writes past the
  buffer.
- the reconciliation below pairs a fill only with the allocation in the
  statement **directly before** it.
- the body is the single `arr[i] = value` statement. Any other store, branch or
  call in the body is a shape the matcher does not accept (multi-statement
  bodies go through fission above).

If neither byte form applies (e.g. `arr : i32[N]` with a non-replicable `value = 42`, or a runtime value over a multi-byte element), no memset — the loop stays a `ForOf` / `ForLoop`, which `auto_vectorize` may later splat-vectorise, and which `unzeroed_alloc` can still recognise as an exhaustive fill.

### Reconciling the fill with the allocation

`let a = T[N]` lowers to `calloc`, which zeroes every byte, and the fill
that follows writes every byte again. One of the two is redundant, and
which one depends on the fill byte (`calloc_elision::reconcile`):

- a **zero** fill repeats what the calloc did → the `ArrayFill` is dropped;
- a **non-zero exhaustive** fill overwrites all of it → `fill_elision` is
  flipped to `Elided` and codegen mallocs raw memory instead.

The two cases are mutually exclusive by their fill byte. The flip needs
three guards: the cover must be exhaustive (`0..count`, or `0..=count-1`)
— a partial fill would leave raw heap bytes readable; the byte must be
non-zero; and the buffer must still route to a tier `drop_insertion` frees
(`array_repeat_freed_when_uninit`), since a stack buffer registers no free
and flipping it would malloc something nobody releases.

Both reconciliations key on `FillByte::Const`: a `FillByte::Runtime` byte
is neither provably zero (so its fill is never dropped) nor provably
non-zero (so the calloc is never flipped away) — a runtime fill does no
calloc reconciliation and the calloc is kept, always sound.

## Copy pattern

```axle
for (i of 0..N) {
    dst[i] = src[i];
}
```
→ `HirStmtKind::ArrayCopy(HirArrayCopyStmt { dst, src, elem_ty, range, lower_mode, bounds })`

`lower_mode` (an `ArrayBulkMode`) is stamped by sema and tells codegen which
intrinsic to emit:

- `Inline { bytes }` for a static byte count up to `MEMCPY_INLINE_MAX_BYTES`,
  emitted as `@llvm.memcpy.inline`;
- `RuntimeIntrinsic` for a dynamic, zero or over-cap count, emitted as the
  general form:

```llvm
call void @llvm.memcpy.p0.p0.i64(ptr dst, ptr src, i64 N * sizeof(T), i1 false)
```

**Conditions**:
- `dst` and `src` are indexable buffers of the same element type — pointers,
  or arrays with a header or a static count (a dynamic `u8[]` included).
- **Copying one element is copying its bytes.** `recognise::bitwise_copied_element`
  is the one door the copy and the shift both pass:

  | Element | Bulk move? | Why |
  |---|---|---|
  | a number, `bool`, `char`, `string`, an object | yes | the element store writes the bytes and nothing else |
  | `Shared<T>`, `Shared<T> \| null` | no | each slot owes a count, which `refcount_balance` takes in front of each element store |

  ```text
  array_idioms          refcount_balance               scope exit
  loop kept       ─►    refcount_inc(src[i]) + store ─► one dec per slot   balanced
  ArrayCopy       ─►    no store to count            ─► one dec per slot   freed in use
  ```
- **Bounds.** When the range lies inside both buffers' static counts the copy
  is `BulkBounds::Proven`. Otherwise it is `BulkBounds::Checked`, carrying
  the length source each replaced guard read; `hir_analyses::length::len_source`
  completes those two exactly as it completes the guards', and codegen checks
  the range once before copying (`loops/bulk_bounds.rs`). The loop stopped the
  program at the first index past either buffer; the copy stops it on the same
  input, before copying rather than after the in-range prefix — a difference no
  program can observe once it has stopped. A side left `Unknown` had no guard,
  and gets no check (`tests/samples/compile_pass/arrays/array_copy_short_source_traps.axle`).
- **No aliasing.** `@llvm.memcpy` is undefined behaviour on overlapping
  operands, and an array value is a pointer — so `let b = a; for i {
  b[i] = a[i] }` would memcpy a buffer onto itself.

  `array_idioms` builds a per-function buffer-provenance `AliasMap` (`alias.rs`) and
  only emits `ArrayCopy` when both receivers are bare locals proven to
  root at **distinct fresh allocations** (`ArrayRepeat` / `NewArray`
  / `ArrayInit`, neither reassigned).

  The reassignment set is seeded by a
  `visit_expr` walk that flags every `lvalue_write_target`, not just a
  top-level `Expression(Assign)` statement — so a sub-expression assignment
  (`foo(a = other)`, `let z = (a = other)`), a `Compound` assign, or an
  `IncDec` rebind also collapses the local's origin to `Unknown`. A
  statement-only scan would let such a sub-expression rebind keep a stale
  `Fresh` origin and admit an overlapping `@llvm.memcpy`.

  A second proof admits the growth step, whose source is a field: `dst` is a
  fresh allocation **declared earlier in the loop's own block**, and, in the
  body's order, named only as an indexed receiver or for its length until at
  most one escape — the store that publishes it — and never after
  (`AliasMap::unshared_until_escape`); `src` does not name it. Until it escapes
  nothing else holds that buffer, so no source can be it.

  The declaration
  being a sibling is what makes "before" hold on every execution: a loop
  around both re-declares the buffer each round, where one declared outside
  would be copied into again after it escaped. When distinctness is not
  provable the loop is left as a plain element copy (always correct).
- **`realloc_idiom` keeps a checked copy's guard.** When it folds a copy
  loop (`while` or `for (i of 0..n)`) into a `realloc`, it deletes the copy it
  subsumes and stamps `CopyBounds::Checked` if the copy was guarded, or if the
  range loop carried a bounds precheck whose guard the deletion would drop, so
  codegen still compares the count before the `realloc`.

  A copy whose count is written between the
  allocation and the copy is refused, because the guard would read the count
  too early.

  A bulk copy that starts above zero is refused too: the stamp's
  `preserved` is the element count the deleted copy kept, and
  `dst[2..8] = src[2..8]` keeps `hi - lo` elements, not `hi` (`starts_at_zero`
  guards the bulk arm).

  Codegen additionally rejects the same-SSA-pointer `arr[i] = arr[i]` case.

## Shift pattern

```axle
for (i of 0..N) {
    a[i + dst] = a[i + src];
}
```
→ `HirStmtKind::ArrayMove(HirArrayMoveStmt { dst, src, elem_ty, range, dst_offset, src_offset })`

Codegen emits:
```llvm
call void @llvm.memmove.p0.p0.i64(ptr a+dst, ptr a+src, i64 N * sizeof(T), i1 false)
```

**Conditions** — all of them, or the loop is left exactly as it is:

- **Copying one element is copying its bytes**, the same door as the copy
  pattern: a shift of `Shared<T>` handles keeps its counted loop.
- **One buffer.** Both receivers peel to the *same* bare local. A shift
  between two different arrays has no aliasing hazard to begin with, and is
  left to the ordinary element copy.
- **Constant offsets.** Each index is `i + <integer literal>`, and both
  offsets must fit an `i64`. An offset no `i64` can name is not an offset
  into any buffer this compiler can allocate, so the idiom is refused rather
  than narrowed — a wrapped offset names the wrong elements, and a memmove is
  the one rewrite where that is silent.
- **`dst_offset < src_offset`.** This is the direction proof. The sequential
  loop writes ascending, so at the moment it writes `a[i + dst]` every higher
  index still holds its original value. When `dst >= src` the write lands on
  an element the loop has not yet read, and each iteration reads what the
  previous one wrote — a cascade with no bulk-op equivalent. The degenerate
  `dst == src` self-store belongs to the same bucket: `memmove` of a span onto
  itself is a no-op, the loop is not.
- **The shifted span is inside the buffer.** The `memmove` addresses
  `[lo + off, hi + off)` on each side with no per-iteration guard, so the whole
  span must be proven inside the buffer: a literal, non-negative ascending
  range and a statically-known count, with `lo + dst_offset >= 0` — a shift
  below the base is an out-of-bounds GEP, poison even on an exactly-sized
  buffer — and, for the highest element addressed,
  `last + src_offset < count`. Both sides share the buffer, so one count
  bounds both. A runtime bound, a reversed range, or a buffer with no proven
  count keeps the guarded scalar loop.

## Guards

| Rule | Where it is held |
|---|---|
| Which buffers are provably distinct | unit tests of `array_idioms/alias.rs` |
| Which statements fission accepts | unit tests of `array_idioms/fission.rs` |
| A copy past a short source still stops | `tests/samples/compile_pass/arrays/array_copy_short_source_traps.axle` |
| Pass order against `unzeroed_alloc` | `test_array_idioms_and_unzeroed_alloc_are_enabled_by_the_same_preset` (`hir_passes/config.rs`) |

## See also

- [`overview.md`](overview.md)
- [`../../codegen/lowering/loops.md`](../../codegen/lowering/loops.md) — how codegen lowers these patterns
- [`structural.md`](structural.md) — `unzeroed_alloc` skips the zero-fill before an ArrayFill

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Copy between two array parameters | Not rewritten. `AliasMap` gives a parameter no fresh origin, so the loop stays an element copy. A `noalias`-style fact stamped on the parameter would let the copy become `ArrayCopy`. | `alias.rs` (`AliasMap::build`, origin of a parameter) fed by an ownership or escape fact |
| Multi-byte runtime fill | Not memset. `FillByte::Runtime` admits only single-byte elements. | `recognise.rs::runtime_fill_admissible`; a wider fill would need a per-element store |
