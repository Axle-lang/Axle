# Lane operations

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

Three equivalent spellings are supported:

| Form | Example | Receiver |
|---|---|---|
| Index | `v[2]` | Instance (vector value) |
| Instance method | `v.lane(0)` | Instance (vector value) |
| Static method | `f64x4.lane(v, 1)` | Type name |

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

## Dispatch

Both lane operations route through the **instance receiver** form:
`v[k]` (index sugar), `v.lane(k)` (instance method). A static-form spelling
is rejected with **E0714** (`vector_op_needs_instance_receiver`).

## See also

- [`../vec-types.md`](../vec-types.md) — supported `(elem, lanes)` shapes
