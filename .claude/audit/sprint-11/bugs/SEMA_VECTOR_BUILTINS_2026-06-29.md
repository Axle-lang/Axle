# Bugs — Vector builtins (sema)

**Date:** 2026-06-29
**Lens:** BUG HUNT in SIMD vector builtins lowering (sema side) — lane-count/element-type
validation (splat, fma, sum, shuffle, blend, mask, cmp), shuffle index bounds, mismatched-lane
operands, reduction type, mask width, builtin arg arity, unsupported element types reaching
codegen. Correctness/UB focus: bad shuffle index, lane mismatch.

**Scope:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/*`  
**Spec ref:** `.claude/docs/simd/{builtins.md, vec-types.md, vector-arith.md}`

---

## Résumé

15 findings across 6 files. Two severity clusters:

- **S2 (11 findings)** — a systemic inconsistency between arity-check recovery and
  type-check recovery (F-01–F-10), plus one inverted diagnostic message (F-11). Arity failures
  correctly return a `HirType::Error` recovery node; type-check failures emit the diagnostic and
  fall through to `make_vec_call` with wrong-typed arguments, leaking mismatched HIR to codegen.
  The spec states: "every per-op `build_*` returns a typed `Error` HIR expression on rejection."
  That invariant holds only for arity mismatches; it is broken for type mismatches across every
  op family.

- **S3 (2 findings)** — a non-const shuffle index silently accepted despite LLVM requiring a
  const mask (F-12), and the wrong diagnostic factory used when an instance-op is called in
  type-name form (F-13).

- **S4 (2 findings)** — a doc-only incomplete enumeration in `VectorElem::is_integer` (F-14)
  and a misleading display-type string for the integer-index slot (F-15).

---

## Findings

### F-01 — `build_splat`: type mismatch does not return error node  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/splat.rs:29-38`

```rust
// splat.rs lines 28-38
let arg = crate::hir_builder::expr::convert_expression(ctx, &args[0]);
if !type_matches_scalar(&arg.ty, shape.elem) {
    ctx.err(SemanticError::vector_method_arg_type(
        &shape.name(),
        op.method_name(),
        shape.elem.name(),
        &ctx.pretty_type(&arg.ty),
        span,
    ));
    // BUG: missing `return ctx.make_error(span, shape.vec());`
}
make_vec_call(ctx, shape, op, vec![arg], span)  // reached even on mismatch
```

When `f32x8.splat(5)` is written (integer arg), E0716 is emitted but execution falls through to
`make_vec_call`. The resulting HIR node is `VectorBuiltin { shape: f32x8, op: Splat }` with an
`i32`-typed argument. Codegen's splat lowerer calls `insertelement <8 x float>, %scalar, i32 0`
and expects `%scalar` to be an LLVM float value; receiving an `i32` value will either produce
illegal IR that fails LLVM verification, or trigger an inkwell `into_float_value()` panic if
codegen checks the value kind via `expect()`.

**Spec:** `builtins.md` §Splat — "sema checks via `type_matches_scalar`; mismatch fires E0716."
`builtins.md` §"Diagnostic recovery" — "every per-op `build_*` returns a typed `Error` HIR
expression (with the per-op result type) on rejection."

**Fix:** Add `return ctx.make_error(span, shape.vec());` immediately after the `ctx.err(...)` call
on line 36.

---

### F-02 — `build_literal_construct`: per-lane type check does not return error node  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/splat.rs:63-75`

```rust
// splat.rs lines 63-75
let hir_args: Vec<HirExpr> = args.iter()
    .map(|a| crate::hir_builder::expr::convert_expression(ctx, a))
    .collect();
for a in &hir_args {
    if !type_matches_scalar(&a.ty, shape.elem) {
        ctx.err(SemanticError::vector_method_arg_type(...));
        // BUG: no return — continues to make_vec_call below
    }
}
make_vec_call(ctx, shape, op, hir_args, span)  // called even with bad-typed args
```

`f32x4(1.0, 2, 3.0, 4.0)` (integer `2` in lane 1) emits one E0716 but still builds a
`LiteralConstruct` call with the wrong-typed HIR expression in slot 1. Codegen's
`lower_literal_construct` chains `insertelement` for each lane and expects each value to match
the lane type; a type mismatch produces invalid IR or an inkwell panic.

The loop emits one diagnostic per bad arg (useful to report all mismatches at once), but after
the loop the code must still gate on whether any error was emitted.

**Fix:** Track a `let mut ok = true;` flag in the loop body, set it to `false` on mismatch, and
after the loop: `if !ok { return ctx.make_error(span, shape.vec()); }`.

---

### F-03 — `build_select`: mask/operand type mismatches do not return error node  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/blend.rs:39-61`

```rust
// blend.rs lines 35-62
let hir_args: Vec<HirExpr> = args.iter()
    .map(|a| crate::hir_builder::expr::convert_expression(ctx, a))
    .collect();
let mask_shape = shape.integer_mask();
if !mask_shape.matches_vec(&hir_args[0].ty) {
    ctx.err(SemanticError::vector_method_arg_type(
        &shape.name(), op.method_name(), &mask_shape.name(), ...,
    ));
    // BUG: no return
}
for (i, a) in hir_args.iter().enumerate().skip(1) {
    if !shape.matches_vec(&a.ty) {
        ctx.err(SemanticError::vector_method_arg_type(...));
        // BUG: no return
    }
}
make_vec_call(ctx, shape, op, hir_args, span)  // always reached
```

Three distinct type-mismatch paths (wrong mask shape, wrong `a` shape, wrong `b` shape) all fall
through to `make_vec_call`. Codegen's `lower_select` calls `icmp ne <mask>, 0` expecting an
integer-vector LLVM value; a float-typed mask arg produces illegal IR.

The `for ... .skip(1)` loop properly reports all a/b mismatches before returning, which is
desirable. The fix should collect the per-arg errors and gate at the end, not short-circuit after
the first mismatch.

**Fix:** Introduce a `let mut valid = true;` flag, set it `false` on any mismatch, and return
`ctx.make_error(span, shape.vec())` after all checks if `!valid`.

---

### F-04 — `build_load`: buf/idx type mismatches do not return error node  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/memory.rs:34-36`

```rust
// memory.rs lines 34-36
check_array_buf_arg(ctx, &hir_args[0], shape, op, span);   // returns ()
check_integer_index_arg(ctx, &hir_args[1], shape, op, span); // returns ()
make_vec_call(ctx, shape, op, hir_args, span)
```

Both `check_array_buf_arg` and `check_integer_index_arg` are `()` returning; when they emit
E0716, the caller still proceeds to `make_vec_call`. Codegen's `lower_load` calls
`compute_index_gep` which expects the first arg to resolve to a pointer into a numeric buffer and
the second to an integer — wrong types produce invalid GEP operands.

**Fix:** Both helper functions should return `bool`; gate on their results before calling
`make_vec_call`.

---

### F-05 — `dispatch_vec_instance` Eq branch: `check_vec_operands` result not checked  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/mod.rs:300-308`

```rust
// mod.rs lines 300-308
VectorOp::Eq => {
    if !expect_arity(ctx, shape, op, &extra, 1, span) {
        return rec_err(ctx, shape, op, span);
    }
    check_vec_operands(ctx, shape, op, &extra, span);  // returns (), BUG: not gated
    let mut a = vec![recv];
    a.extend(extra);   // wrong-typed extra[0] included
    a
}
// ... line 364:
make_vec_call(ctx, shape, op, hir_args, span)
```

`a.eq(wrongtype)` emits E0716 for `extra[0]` but the wrong-typed operand is still appended to
`hir_args`. Codegen's `lower_eq` calls `fcmp oeq` or `icmp eq`, both of which require both
operands to share the same LLVM type; a type mismatch produces invalid IR.

**Fix:** `check_vec_operands` should return `bool`; the caller should return `rec_err(...)` on
`false`.

---

### F-06 — `dispatch_vec_instance` Fma branch: `check_vec_operands` result not checked  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/mod.rs:310-325`

```rust
// mod.rs lines 310-325
VectorOp::Fma => {
    if !shape.elem.is_float() {
        ctx.err(SemanticError::vector_op_requires_float(...));
        return ctx.make_error(span, shape.vec());  // ✓ this path is correct
    }
    if !expect_arity(ctx, shape, op, &extra, 2, span) {
        return ctx.make_error(span, shape.vec());  // ✓ correct
    }
    check_vec_operands(ctx, shape, op, &extra, span);  // BUG: returns ()
    let mut a = vec![recv];
    a.extend(extra);  // cross-shape b/c operands included
    a
}
```

The float-lane guard and arity guard both correctly return error nodes. The shape check for the
`b` and `c` operands does not. A call like `f32x8.fma(a, b_wrong_shape, c)` with `b_wrong_shape`
being `f64x4` emits E0716 but the `f64x4`-typed argument is still passed to `make_vec_call`. The
resulting `VectorBuiltin { shape: f32x8, op: Fma }` call with a mixed-type arg list either goes
to the runtime kernel path (where the spill/reload would write wrong memory widths) or the inline
intrinsic path (where `llvm.fma.v8f32` receives a `<4 x double>` argument, producing illegal IR).

**Fix:** Same as F-05: `check_vec_operands` returns `bool`; gate on it.

---

### F-07 — `dispatch_vec_instance` Store branch: buf/idx checks not gated  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/mod.rs:338-347`

```rust
// mod.rs lines 338-347
VectorOp::Store => {
    if !expect_arity(ctx, shape, op, &extra, 2, span) {
        return ctx.make_error(span, HirType::Unit);  // ✓ arity correct
    }
    shape::check_array_buf_arg(ctx, &extra[0], shape, op, span);   // BUG: returns ()
    shape::check_integer_index_arg(ctx, &extra[1], shape, op, span); // BUG: returns ()
    let mut a = extra;  // includes wrong-typed extra[0] / extra[1]
    a.push(recv);
    a
}
```

Parallel pattern to F-04 but on the instance path. A `v.store(wrong_buf, right_idx)` emits E0716
for the wrong buf type but the wrong-typed buf arg still enters the HIR args list and reaches
`lower_store`'s `compute_index_gep`.

**Fix:** Return `bool` from both helpers; gate.

---

### F-08 — `dispatch_vec_instance` Shuffle branch: `check_shuffle_indices_arg` result not gated  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/mod.rs:328-335`

```rust
// mod.rs lines 328-335
VectorOp::Shuffle => {
    if !expect_arity(ctx, shape, op, &extra, 1, span) {
        return ctx.make_error(span, shape.vec());  // ✓
    }
    shape::check_shuffle_indices_arg(ctx, &extra[0], shape, span);  // BUG: returns ()
    let mut a = vec![recv];
    a.extend(extra);  // type-wrong or range-invalid indices still here
    a
}
```

`check_shuffle_indices_arg` returns `()` in all cases (both on type error and on range error).
When the indices arg is the wrong type (e.g. `i64[4]` instead of `i32[4]`), E0716 is emitted but
the wrong-typed arg reaches `make_vec_call`. Codegen's `lower_shuffle` calls
`build_shuffle_vector` which requires the mask operand to be a `VectorValue` of `i32` elements;
a wrong-type arg causes an inkwell panic or illegal IR.

**Fix:** `check_shuffle_indices_arg` should return `bool`; the caller should gate on it.

---

### F-09 — `build_lane_extract`: `validate_lane_index` result not gated  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/lane.rs:73-74`

```rust
// lane.rs lines 72-75
pub(crate) fn build_lane_extract(ctx, shape, recv, idx, span) -> HirExpr {
    validate_lane_index(ctx, shape, VectorOp::Extract, &idx, span);  // returns ()
    make_vec_call(ctx, shape, VectorOp::Extract, vec![recv, idx], span)
}
```

`validate_lane_index` can emit three different E0716 diagnostics:
1. `idx` is not an integer type → `vector_method_arg_type` (lines 31-38 of `lane.rs`).
2. `idx` const-folds to `None` → `vector_lane_index_not_const` (line 43).
3. `idx` is out of `[0, lanes)` → `vector_lane_index_out_of_range` (lines 46-52).

In all three cases the function returns `()` and `make_vec_call` is still called with the
invalid `idx`. For case 1, codegen's `lower_extract` calls `extractelement` expecting an `i32`
index, which is invalid with a float- or bool-typed index. For case 3, an OOB literal index
`v[999]` on an `f32x8` produces an `extractelement` with an out-of-bounds constant, which is
undefined behavior per LLVM semantics (the result is a poison value).

The OOB index reaching IR is the most critical path: LLVM accepts it without an error, producing
a poison value that silently corrupts the register. Sema is the only UB guard here.

**Fix:** `validate_lane_index` should return `bool`; `build_lane_extract` should gate:
```rust
if !validate_lane_index(...) {
    return ctx.make_error(span, shape.elem.to_hir_type());
}
```

---

### F-10 — `build_lane_insert`: `validate_lane_index` + val type check both not gated  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/lane.rs:87-97`

```rust
// lane.rs lines 86-97
pub(crate) fn build_lane_insert(ctx, shape, recv, idx, val, span) -> HirExpr {
    validate_lane_index(ctx, shape, VectorOp::Insert, &idx, span);  // BUG: returns ()
    if !type_matches_scalar(&val.ty, shape.elem) {
        ctx.err(SemanticError::vector_method_arg_type(
            &shape.name(), VectorOp::Insert.method_name(), shape.elem.name(), ...,
        ));
        // BUG: no return
    }
    make_vec_call(ctx, shape, VectorOp::Insert, vec![recv, idx, val], span)
}
```

Two independent paths, both non-gating:

1. `validate_lane_index` non-gating (same as F-09 for `Insert`): OOB index produces a
   poison-generating `insertelement` with an OOB lane constant.

2. `val` type mismatch: `v.withLane(2, wrongtype)` emits E0716 for `val` but the wrong-typed
   `val` reaches `insertelement`, which requires the inserted value to match the vector's element
   type; a mismatch produces illegal IR.

**Fix:** Return `bool` from `validate_lane_index`; track `val` check outcome; return error node
on any failure.

---

### F-11 — `check_movemask_shape`: inverted diagnostic message  [S2]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/mask.rs:33-39`

```rust
// mask.rs lines 31-39
pub(super) fn check_movemask_shape(ctx: &mut LowerCtx, shape: VectorShape, span: Span) -> bool {
    let op = VectorOp::Movemask;
    if shape.elem.is_float() {
        // "Lane-kind code (E0718) shared with Fma, reframed as integer-only."
        ctx.err(SemanticError::vector_op_requires_float(
            &shape.name(),
            op.method_name(),
            span,
        ));
        return false;
    }
```

The factory `vector_op_requires_float` produces:
> "`f32x8.movemask` requires a **floating-point** lane type (f32 / f64)"

But the error is triggered precisely because the receiver IS float-lane and movemask requires
**integer** lanes. The message is semantically inverted. A user who writes `f32v.movemask()`
reads "requires a floating-point lane type" — which sounds like they did the right thing.

The comment on line 34 acknowledges the reuse ("reframed as integer-only") but the factory
message contradicts the intent. The test `test_movemask_float_lanes_rejected_e0718` (line 65)
only asserts `e.code == ErrorCode::E0718`, not the message content, so the inversion passes
undetected.

The `Movemask` op should have its own diagnostic factory, or `vector_op_requires_float` should
be generalized to `vector_op_lane_kind_mismatch(vec_type, op, required_kind, got_kind)`.

**Fix:** Add a dedicated `vector_op_requires_integer` factory (or a generalized
`vector_lane_kind_required` factory) in `error/msg/simd.rs` and use it in
`check_movemask_shape`. Update the test to also assert on the message direction.

---

### F-12 — Non-const shuffle index silently accepted despite LLVM const requirement  [S3]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/shape.rs:113-131`

```rust
// shape.rs lines 113-131
if let HirExprKind::ArrayInit(elems) = &arg.kind {
    let valid_hi = 2 * shape.lanes as i64;
    for elem in elems {
        if let Some(v) = int_eval::try_eval(elem) {
            if v < 0 || v >= valid_hi {
                ctx.err(SemanticError::vector_shuffle_index_out_of_range(...));
            }
        }
        // Non-const elements: silently accepted; a future const-only
        // restriction would add a `vector_lane_index_not_const`-style
        // diagnostic here.
    }
}
```

When `int_eval::try_eval(elem)` returns `None` (runtime-valued element), the entry is silently
accepted. However, `builtins.md` §Shuffle states: "LLVM requires the mask operand to be a
**constant** `<lanes x i32>` vector; sema is the only line of defence (a non-const reaching
codegen would be rejected by LLVM IR verification at link time)."

The two statements in the spec conflict — the inline comment treats const-only as a "future
constraint", but the builtins.md spec says sema is the sole guard against an LLVM IR
verification failure. In practice, codegen's `lower_shuffle` calls `build_shuffle_vector` which
requires the mask to be a constant vector; a non-const element causes codegen to either panic
(if it calls `const_vector()` on a non-constant LLVM value) or emit a module that fails LLVM
`verifyModule()`, producing a cryptic LLVM error rather than a user-facing E0716.

Example:
```axle
let i : i32 = get_idx();
v.shuffle([0, i, 2, 3])  // i is not const-foldable → silently accepted by sema
```

**Fix:** Replace the silent skip with:
```rust
None => {
    ctx.err(SemanticError::vector_lane_index_not_const(&shape.name(), span));
}
```
(the `vector_lane_index_not_const` factory already exists for lane extraction — reuse it here
with a suitably adapted hint, or add `vector_shuffle_index_not_const` if the message needs to
differ). The note in `builtins.md` §Shuffle should be updated to remove the "future constraint"
language and confirm the restriction is enforced.

---

### F-13 — Wrong diagnostic factory for type-name-only ops called via value receiver  [S3]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/mod.rs:247-258`

```rust
// mod.rs lines 247-258
if matches!(
    op,
    VectorOp::Splat | VectorOp::Load | VectorOp::LiteralConstruct | VectorOp::Select
) {
    ctx.err(SemanticError::vector_method_unknown(
        &shape.name(),
        method,
        span,
    ));
    ctx.walk_args_for_errors(args);
    return ctx.make_error(span, HirType::Unit);
}
```

`vector_method_unknown` produces: "Vector type `f32x8` has no method `select`." But `select`
DOES exist — it is simply not an instance-form op. A user who writes `v.select(mask, a, b)` (value
receiver instead of `f32x4.select(mask, a, b)`) gets a misleading "no such method" error with no
actionable hint.

The existing `vector_op_needs_instance_receiver` factory addresses the inverse case (an instance
op called in type-name form). There is no factory for the reverse: "this op requires the
type-name receiver." The result is that:
- `f32x8.sum(v)` → correct: "operates on a vector value, not the f32x8 type"
- `v.select(mask, a, b)` → wrong: "has no method select"

**Fix:** Add a `vector_op_requires_type_name_receiver(vec_type: &str, method: &str) = E0714`
factory in `error/msg/simd.rs`:
```
"`{method}` must be called on the type name: `{vec_type}.{method}(…)`, not on a vector value."
```
Use it in the guard block above instead of `vector_method_unknown`. `LiteralConstruct` can
keep `vector_method_unknown` since it has no method name at all.

---

### F-14 — `VectorElem::is_integer()` docstring omits unsigned variants  [S4]

**File:** `crates/axle_hir/src/expr/vector_op.rs:199-202`

```rust
/// `true` for `i8` / `i16` / `i32` / `i64`.
pub fn is_integer(self) -> bool {
    !self.is_float()
}
```

The implementation returns `true` for all eight non-float kinds: `I8`, `I16`, `I32`, `I64`,
`U8`, `U16`, `U32`, `U64`. The docstring omits the four unsigned variants. A developer reading
the doc might incorrectly assume `VectorElem::U8.is_integer() == false` and add a separate
unsigned path — creating a latent logic divergence.

The `mask.rs` use of `shape.elem.is_float()` (rather than `!shape.elem.is_integer()`) happens to
be unaffected, but future callers of `is_integer()` could be misled.

**Fix:** Update the docstring:
```
/// `true` for all integer lane kinds: `i8` / `i16` / `i32` / `i64` and
/// their unsigned counterparts `u8` / `u16` / `u32` / `u64`.
```

---

### F-15 — `INDEX_ARG_EXPECTED_TY` diagnostic display name misleads ("i64" vs "integer")  [S4]

**File:** `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtins/shape.rs:56`

```rust
/// Diagnostic-side display name of the expected integer type for
/// the `i` slot of `Tx<L>.load(buf, i)` / `.store(buf, i, v)`. Any
/// integer width is accepted at sema; codegen widens to `i64` via
/// `compute_index_gep`.
const INDEX_ARG_EXPECTED_TY: &str = "i64";
```

The constant is used as the `expected` parameter of `vector_method_arg_type`. When a user passes
a non-integer index (e.g. `f32`), the diagnostic reads: "expected `i64`, got `f32`." This is
misleading: sema accepts any integer width (i8, i16, i32, i64). A user might read the error and
narrow-cast to `i64` when `i32` would have been fine.

The comment explains the design correctly ("any integer width accepted"), but the display name
contradicts it.

**Fix:** Change `INDEX_ARG_EXPECTED_TY` to `"integer"` (consistent with `LANE_INDEX_EXPECTED_TY
= "integer"` in `lane.rs:61`):
```rust
const INDEX_ARG_EXPECTED_TY: &str = "integer";
```

---

## Doublons

**F-01 through F-10 share one root cause** — type-check helpers return `()` and callers never gate
on them. The asymmetry with `expect_arity` (which returns `bool` and whose `false` branch always
returns an error node) makes the inconsistency structural. These are 10 distinct instances in 5
files, not the same line, but they stem from one design decision:

| Helper | Returns | Called in |
|---|---|---|
| `expect_arity` | `bool` — callers gate ✓ | all ops |
| `type_matches_scalar` | `bool` — callers DON'T gate ✗ | F-01, F-02, F-10 |
| `check_vec_operands` | `()` — callers don't gate ✗ | F-05, F-06 |
| `check_array_buf_arg` | `()` — callers don't gate ✗ | F-04, F-07 |
| `check_integer_index_arg` | `()` — callers don't gate ✗ | F-04, F-07 |
| `check_shuffle_indices_arg` | `()` — callers don't gate ✗ | F-08, F-12 |
| `validate_lane_index` | `()` — callers don't gate ✗ | F-09, F-10 |

The systemic fix: change all `()` returning checks to `bool` and have all callers return error
nodes on `false`. **F-01 through F-10 can be addressed in a single focused PR** by converting
these return types and adding guards at each call site.

**F-12 (non-const shuffle) partially overlaps F-08** (shuffle indices check not gated): both
involve `check_shuffle_indices_arg`. F-08 is about the caller not gating on the function's `()`
return; F-12 is about the function itself silently accepting non-const elements instead of
emitting E0716. The fix for F-08 (return `bool`) enables the fix for F-12 (emit diagnostic for
non-const, contribute to `false` return) to propagate through. They should be fixed together.

**F-11 (inverted movemask message)** is independent. No other finding shares its root cause.

**F-13 (wrong factory for value-receiver Select/Load)** is independent. The fix only adds a
new factory and swaps the call site; no overlap with the type-check bug cluster.

---

## Synthèse priorisée

| Priority | Finding(s) | Severity | Root cause | Impact |
|---|---|---|---|---|
| 1 | F-09, F-10 (OOB lane index) | S2 | `validate_lane_index` returns `()` | OOB index produces LLVM `extractelement`/`insertelement` with an OOB constant — poison value silently corrupts register; sema is the sole UB gate |
| 2 | F-11 (inverted movemask message) | S2 | Wrong factory reused | User calling `f32v.movemask()` reads "requires a floating-point lane type" — directly contradicts the actual requirement; E0718 code is correct, message is wrong |
| 3 | F-01, F-02, F-03, F-04, F-05, F-06, F-07, F-08 (type leak to codegen) | S2 | `()` returning checks not gated | Type-mismatched args reach codegen lowerers; expected: error node; actual: `VectorBuiltin` call with wrong-type arg. If codegen runs with sema errors (to gather more diagnostics), this can trigger inkwell `into_*_value()` panics or LLVM IR validation failures |
| 4 | F-12 (non-const shuffle silent) | S3 | Missing `None` arm in `int_eval` loop | Non-const shuffle index deferred to cryptic LLVM IR verification failure instead of user-facing E0716 at sema time; spec self-contradicts (`"future constraint"` vs `"sema is the only line of defence"`) |
| 5 | F-13 (wrong factory for value-receiver producers) | S3 | No dedicated factory for the case | `v.select(mask, a, b)` gives "has no method select" — no guidance toward the correct `f32x4.select(mask, a, b)` form |
| 6 | F-14 (is_integer doc omits unsigned) | S4 | Incomplete docstring | Latent misunderstanding risk for developers adding unsigned-lane paths |
| 7 | F-15 (INDEX_ARG_EXPECTED_TY = "i64") | S4 | Display name != actual constraint | Narrow-cast advice in error message ("expected i64") when any integer is fine; inconsistent with `LANE_INDEX_EXPECTED_TY = "integer"` in the same module |

**Recommended action sequence:**

1. Fix F-09, F-10 first (OOB lane index → poison UB). Change `validate_lane_index` to return
   `bool`; gate in both callers with `return ctx.make_error(...)`.

2. Fix F-11 (inverted movemask message). Add `vector_op_requires_integer` factory; update test
   to assert message direction.

3. Fix F-01 through F-08 as a single PR ("type-check helpers return bool"). Systematically
   convert all `()` returning check functions to `bool`; gate all call sites. This resolves
   the entire "emit error but continue to `make_vec_call`" class.

4. Fix F-12 (non-const shuffle). Add `None => ctx.err(vector_lane_index_not_const(...))` arm;
   have `check_shuffle_indices_arg` return `bool` (already required by fix #3). Reconcile the
   `builtins.md` comment.

5. Fix F-13 (wrong factory). Add `vector_op_requires_type_name_receiver`; swap call site.

6. Fix F-14, F-15 (doc/display strings). One-line changes each.

---

## Statut 2026-07-04

Passe de fix `83c0b3f7` — *"gate the vector-builtin type checks so bad HIR never reaches codegen"*. Preuves vérifiées par lecture directe des fichiers concernés.

**Cluster F-01…F-10 (type-leak vers codegen) — RÉSOLU.** La racine systémique (helpers `()` non gatés) est fermée : tous les validateurs renvoient désormais `bool` et chaque call-site retourne un nœud d'erreur sur `false`.

- **F-01** `build_splat` — RÉSOLU. `splat.rs:37` : `return ctx.make_error(span, shape.vec());` immédiatement après le `ctx.err(...)`.
- **F-02** `build_literal_construct` — RÉSOLU. `splat.rs:65-80` : drapeau `let mut all_ok = true;` positionné à `false` par lane fautive, puis `if !all_ok { return ctx.make_error(...); }` — tous les mismatchs sont rapportés avant de gater.
- **F-03** `build_select` (mask/opérandes) — RÉSOLU. `check_vec_operands` renvoie `bool` ; le branchement `Select` est rejeté en amont par le guard `vector_op_needs_type_receiver` (`mod.rs:249-260`, receveur-type requis).
- **F-04** `build_load` (buf/idx) — RÉSOLU. `shape.rs:31-54` (`check_array_buf_arg`) + `:66-84` (`check_integer_index_arg`) renvoient `bool` ; gatés au call-site.
- **F-05** Eq — RÉSOLU. `mod.rs:306-308` : `if !check_vec_operands(...) { return rec_err(...); }`.
- **F-06** Fma — RÉSOLU. `mod.rs:326-328` : idem après les guards float-lane + arity déjà corrects.
- **F-07** Store — RÉSOLU. `mod.rs:350-354` : `buf_ok` / `idx_ok` collectés, `if !buf_ok || !idx_ok { return ctx.make_error(span, HirType::Unit); }`.
- **F-08** Shuffle (arg non gaté) — RÉSOLU. `mod.rs:338-340` : `if !shape::check_shuffle_indices_arg(...) { return ctx.make_error(span, shape.vec()); }`.
- **F-09** `build_lane_extract` (OOB → poison) — RÉSOLU. `validate_lane_index` renvoie `bool` (`lane.rs:29-65`, un `false` sur non-entier / non-const / hors `[0,lanes)`) ; gaté `lane.rs:82-84`.
- **F-10** `build_lane_insert` (OOB idx + val) — RÉSOLU. `lane.rs:98-111` : `idx_ok` ET `val_ok` évalués puis `if !idx_ok || !val_ok { return ctx.make_error(span, shape.vec()); }`.

**F-11** movemask message inversé — RÉSOLU. Factory dédiée `vector_op_requires_integer` (E0718) créée (`axle_sema/src/error/msg/simd.rs:116`) et appelée dans `check_movemask_shape` (`mask.rs:36`). Le message ne dit plus "requires floating-point".

**F-12** index shuffle non-const silencieusement accepté — RÉSOLU. `shape.rs:140-146` : l'arm `None` de `int_eval::try_eval` émet désormais `vector_shuffle_index_not_const` (nouvelle factory E0716, `simd.rs:58`) et positionne `all_ok = false`.

**F-13** mauvaise factory pour producteurs appelés en receveur-valeur — RÉSOLU. `mod.rs:253` utilise `vector_op_needs_type_receiver` (E0714, `simd.rs:25`) au lieu de `vector_method_unknown` ; le guard couvre `Splat | Load | LiteralConstruct | Select`.

**F-14** doc `is_integer()` — RÉSOLU. `axle_hir/src/expr/vector_op.rs:199-201` : la doc énumère maintenant les 8 lanes entières (signées + `u8/u16/u32/u64`).

**F-15** `INDEX_ARG_EXPECTED_TY = "i64"` — RÉSIDUEL (S4, cosmétique, accepté). Aucun changement dans `83c0b3f7` : `shape.rs:60` conserve `"i64"`. Le commentaire de tête documente le design (toute largeur entière acceptée, codegen élargit à `i64`) ; le display n'est pas jugé un défaut. Divergence bénigne avec `LANE_INDEX_EXPECTED_TY = "integer"` (`lane.rs:70`) laissée en l'état — pas de trou de correction.

**Nouveau — RÉSIDUEL-latent (même classe que F-12, hors cas non-const).** Le contrôle de valeur des indices de `shuffle` ne s'exécute que lorsque l'argument est un littéral `ArrayInit` : `shape.rs:126` gate la boucle par `if let HirExprKind::ArrayInit(elems) = &arg.kind`. Un argument shuffle qui est une **variable** de type `i32[lanes]` (p. ex. `let m : i32[4] = ...; v.shuffle(m)`) passe le contrôle de type de surface (`type_ok`, `shape.rs:106-112`) mais **saute entièrement** la validation d'éléments (bornes `[0, 2*lanes)` + const-ness). Le mask `shufflevector` étant requis constant par LLVM, une variable non-const atteindrait codegen et échouerait à la vérification IR au lieu d'un E0716 sema. Non-fermé par `83c0b3f7`. Fermeture propre : rejeter tout argument shuffle qui n'est pas un `ArrayInit` const-foldable (ou const-évaluer la variable quand sa valeur est connue).

**Verdict :** quasi-clos. 13/13 findings d'origine fixés (F-15 accepté sans changement) ; subsiste un unique RÉSIDUEL-latent (shuffle-via-variable). Rapport conservé pour ce résiduel.
