# Lane operations

**What.** `Extract` reads one lane, and `Insert` writes one lane into a copy of a vector.

**Why.** A single lane is the scalar a program names by index, so both operations need a constant, in-range index that sema checks before codegen runs.

**How.** Each lowers to one LLVM `extractelement` or `insertelement`.

This page covers the two operations that read from and write to individual lanes: `Extract` and `Insert`.

## `Extract` — `v[k]` / `v.lane(k)`

Pull the scalar in lane `k` out of a vector (`extractelement`).

- **Arity**: the index `v[k]` and instance `v.lane(k)` forms take 1
  trailing arg (`k`).
- **Args**: `k` must be an integer that const-folds (via
  `int_eval::try_eval`) to a value in `[0, lanes)`. A non-integer fires
  **E0716** (`vector_method_arg_type`); a non-const fires **E0716**
  (`vector_lane_index_not_const`); out-of-range fires **E0716**
  (`vector_lane_index_out_of_range`).
- **Result**: the lane scalar `elem`.
- **Sema**: `vector_builtins/lane.rs::build_lane_extract` (the SSOT,
  shared by the index and instance spellings).
- **Codegen**: `vector_builtins/extract.rs::lower_extract` —
  `extractelement <lanes x elem> %v, %k`. Codegen reads the already-typed
  index expression directly; the const-ness was decided in sema
  (CONV-001).

The index form `v[k]` is sugar for `v.lane(k)`, intercepted in
`mem::collections::index_access` before the array path.

Two spellings are supported, and the type-name spelling is refused:

| Form | Example | Receiver |
|---|---|---|
| Index | `v[2]` | Instance (vector value) |
| Instance method | `v.lane(0)` | Instance (vector value) |

## `Insert` — `v.withLane(k, x)`

Non-destructive lane insertion: a NEW `Vec<elem, lanes>` equal to `v`
with lane `k` replaced by `x` (`insertelement`). The original `v` is an
unchanged SSA value.

- **Arity**: the instance form `v.withLane(k, x)` takes 2 trailing args
  (`k`, `x`).
- **Args**: `k` validated identically to `Extract`; `x` must be the lane
  scalar (`type_matches_scalar`, **E0716** on mismatch).
- **Result**: `Vec<elem, lanes>` (= `shape.vec()`).
- **Sema**: `vector_builtins/lane.rs::build_lane_insert` (SSOT).
- **Codegen**: `vector_builtins/insert.rs::lower_insert` —
  `insertelement <lanes x elem> %v, %x, %k`.

```text
v : f32x4        [ lane 0 ][ lane 1 ][ lane 2 ][ lane 3 ]

v[2]              extractelement  ──►  f32            (lane 2, read only)
v.withLane(2, x)  insertelement   ──►  new f32x4      (lane 2 replaced, v unchanged)
```

## Dispatch

Both lane operations route through the **instance receiver** form:
`v[k]` (index sugar), `v.lane(k)` (instance method). A static-form spelling
is rejected with **E0714** (`vector_op_needs_instance_receiver`).

## See also

- [`../vec-types.md`](../vec-types.md) — supported `(elem, lanes)` shapes

Samples: `tests/samples/compile_pass/simd/lane_extract.axle` and
`tests/samples/compile_pass/simd/withlane_roundtrip.axle` (both spellings,
end to end).

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A lane index known only at run time (`v[i]` with a variable `i`) | not built, by design: sema requires a const-folded index and refuses the rest with **E0716**; LLVM's `extractelement` would accept a runtime index, so the refusal is a sema decision | `vector_builtins/lane.rs::validate_lane_index` |
