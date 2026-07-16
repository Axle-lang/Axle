# Array idioms — fill → memset, copy → memcpy

`hir_passes/array_idioms/` (`mod.rs` + `alias.rs` + `calloc_elision.rs` + `for_loop.rs` + `recognise.rs` + `fission.rs`) — recognises canonical fill / copy loops and rewrites them as `HirStmtKind::ArrayFill` / `ArrayCopy`. Codegen lowers them to `@llvm.memset` / `@llvm.memcpy`.

## Both loop forms feed one matcher

The `for i of lo..hi` and the C-style `for (i = lo; i < hi; i++)` are normalised to the **same** `(LocalId, HirRangeBinary)` couple before recognition, so both fill / copy the same way:

- `recognise.rs::recognise_fill_or_copy(induction, range, body, …)` is the shared body matcher for a single-statement body — it never inspects a loop header, only the `arr[i] = …` body over a given induction + range. It delegates to `recognise.rs::recognise_assign`, the lower-level matcher over one already-extracted `Assign` expression.
- `mod.rs::try_rewrite_for_of` extracts the couple straight from the `ForOf` range.
- `for_loop.rs::try_rewrite_for_loop` normalises a counted C-style loop: `init` gives `(i, lo)`, `cond` (`i < hi` / `i <= hi`, induction on the left) gives `(hi, inclusive)`, and `update` must be a **unit ascending** step (`i++`, `i += 1`, `i = i + 1`). Descending / non-order compares, non-unit steps, and bounds that read the induction variable (non-hoistable) leave the `ForLoop` untouched.

## Multi-statement loop-body fission

A body of exactly one statement reaches `recognise_fill_or_copy` directly. A body carrying other, independent statements alongside the idiom statement — `for i of 0..n { a[i] = 0; count = count + 1; }` — goes through `fission.rs::try_peel` instead, once the direct match fails, for both loop forms.

`try_peel` locates the single statement matching the idiom shape (via `recognise_assign`) and checks every OTHER statement against a narrow whitelist: a fresh `let` (or an uninitialised `let x;`) or a plain local assignment / compound-assignment / increment, all built from `HirExpr::is_pure_arith_leaf` — no memory read, no call, no allocation, no `if` / nested loop / `break` / `continue` / `return` / `throw`. The write target is additionally checked against the induction variable and the peeled bulk op's buffer-root local(s), so an "other" statement can never re-point the array variable (or the loop counter) out from under it.

Two consequences fall out of that whitelist by construction, not by extra bookkeeping: an "other" statement can never observe or corrupt the peeled buffer(s) (no memory read at all is in the whitelist), and the residual loop can never exit early (nothing in the whitelist can call, branch, or propagate an exception) — so it always completes the same `N` iterations the original loop would have. That means the peeled bulk op's position relative to the residual loop is behaviourally irrelevant, which is what makes emitting it unconditionally, ahead of a loop that might otherwise have stopped short, sound.

On success two statements replace the original loop: the peeled `ArrayFill` / `ArrayCopy`, then a residual loop of the same kind and range, body shrunk to the other statements. Ambiguous shapes — zero or more than one statement matching the idiom shape — are conservatively left as a plain loop, as is any body where an other-statement fails the whitelist.

## Fill pattern

```axle
for (i of 0..N) {
    arr[i] = value;
}
```
→ `HirStmtKind::ArrayFill { dst: arr, value, range, fill_byte }`

Codegen emits:
```llvm
call void @llvm.memset.p0.i64(ptr arr, i8 byte, i64 N * sizeof(T), i1 false)
```

`fill_byte : FillByte` is the settled memset byte codegen reads (CONV-001):

- **`FillByte::Const(b)`** — `value`'s storage bytes are a proven tiling of one constant byte (`extract_fill_byte`), passed as a constant `i8`.
- **`FillByte::Runtime(expr)`** — a **single-byte element** (`storage_byte_size == 1`, i.e. `i8` / `bool`) filled with a **loop-invariant, side-effect-free** value (a pure arithmetic leaf over locals / params / literals that does not read the induction variable). Codegen evaluates `expr` once and feeds it as the runtime `i8` memset operand. A multi-byte element can't be filled from one runtime byte, so it never reaches this variant.

**Conditions**:
- the byte is settled as above (`FillByte::Const` or a single-byte `FillByte::Runtime`).
- `N` can be constant or dynamic.
- No aliasing of `arr` in the body.
- No nested conditional store.

If neither byte form applies (e.g. `arr : i32[N]` with a non-replicable `value = 42`, or a runtime value over a multi-byte element), no memset — the loop stays a `ForOf` / `ForLoop`, which `auto_vectorize` may later splat-vectorise, and which `uninit_alloc` can still recognise as an exhaustive fill.

### Reconciling the fill with the allocation

`let a = T[N]` lowers to `calloc`, which zeroes every byte, and the fill
that follows writes every byte again. One of the two is redundant, and
which one depends on the fill byte (`calloc_elision::reconcile`):

- a **zero** fill repeats what the calloc did → the `ArrayFill` is dropped;
- a **non-zero exhaustive** fill overwrites all of it → `uninit_ok` is
  flipped and codegen mallocs raw memory instead.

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
→ `HirStmtKind::ArrayCopy { dst, src, count: N }`

Codegen emits:
```llvm
call void @llvm.memcpy.p0.p0.i64(ptr dst, ptr src, i64 N * sizeof(T), i1 false)
```

**Conditions**:
- `dst` and `src` are arrays / pointers of the same type.
- **No aliasing.** `@llvm.memcpy` is undefined behaviour on overlapping
  operands, and an array value is a pointer — so `let b = a; for i {
  b[i] = a[i] }` would memcpy a buffer onto itself. `array_idioms`
  builds a per-function buffer-provenance `AliasMap` (`alias.rs`) and
  only emits `ArrayCopy` when both receivers are bare locals proven to
  root at **distinct fresh allocations** (`ArrayRepeat` / `MallocArray`
  / `ArrayInit`, neither reassigned). The reassignment set is seeded by a
  `visit_expr` walk that flags every `lvalue_write_target`, not just a
  top-level `Expression(Assign)` statement — so a sub-expression assignment
  (`foo(a = other)`, `let z = (a = other)`), a `Compound` assign, or an
  `IncDec` rebind also collapses the local's origin to `Unknown`. A
  statement-only scan would let such a sub-expression rebind keep a stale
  `Fresh` origin and admit an overlapping `@llvm.memcpy`. When distinctness
  is not provable the loop is left as a plain element copy (always correct).
  Codegen additionally rejects the same-SSA-pointer `arr[i] = arr[i]` case.

## See also

- [`overview.md`](overview.md)
- [`../../codegen/lowering/loops.md`](../../codegen/lowering/loops.md) — how codegen lowers these patterns
- [`structural.md`](structural.md) — `uninit_alloc` skips the zero-fill before an ArrayFill
