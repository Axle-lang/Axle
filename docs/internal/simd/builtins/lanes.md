# Lane operations

**What.** `Extract` reads one lane, and `Insert` writes one lane into a copy of a vector.

**Why.** A single lane is the scalar a program names by index, so both operations need a constant, in-range index that sema checks before codegen runs.

**How.** Each lowers to one LLVM `extractelement` or `insertelement`.

| Op | Surface | Trailing args | Result | Lowers to |
|---|---|---|---|---|
| `Extract` | `v[k]`, `v.lane(k)` | `k` | the lane scalar `elem` | `extractelement <L x elem> %v, %k` |
| `Insert` | `v.withLane(k, x)` | `k`, `x` | a new `Vec<elem, L>` | `insertelement <L x elem> %v, %x, %k` |

Both are **instance** forms: the receiver is a vector value. The type-name
spelling is **E0714** (`vector_op_needs_instance_receiver`).

```text
v : f32x4        [ lane 0 ][ lane 1 ][ lane 2 ][ lane 3 ]

v[2]              extractelement  ──►  f32            (lane 2, read only)
v.withLane(2, x)  insertelement   ──►  new f32x4      (lane 2 replaced, v unchanged)
```

## The lane index

Sema validates `k` once, in `vector_builtins/lane.rs::validate_lane_index`,
for both operations:

1. `k` is an integer — otherwise **E0716** (`vector_method_arg_type`);
2. `k` const-folds through `int_eval::try_eval` — otherwise **E0716**
   (`vector_lane_index_not_const`);
3. `k` lies in `[0, lanes)` — otherwise **E0716**
   (`vector_lane_index_out_of_range`).

A failed check stops HIR construction: an out-of-range lane reaching
`extractelement` / `insertelement` is poison, so sema is the only guard.
Codegen reads the already-typed index expression directly; the const-ness was
decided in sema (CONV-001).

## `Extract` — `v[k]` / `v.lane(k)`

Pulls the scalar in lane `k` out of a vector.

- **Arity**: one trailing arg, `k`; a wrong count is **E0715**.
- **Sema**: `vector_builtins/lane.rs::build_lane_extract`, the one builder both
  spellings share. The index form `v[k]` is sugar for `v.lane(k)`, intercepted
  in `mem::collections::index_access` before the array path.
- **Codegen**: `vector_builtins/lanes/extract.rs::lower_extract`.

## `Insert` — `v.withLane(k, x)`

A NEW `Vec<elem, lanes>` equal to `v` with lane `k` replaced by `x`. The
original `v` is an unchanged SSA value.

- **Arity**: two trailing args, `k` and `x`.
- **Args**: `k` validated as above; `x` must be the lane scalar
  (`type_matches_scalar`, **E0716** on mismatch). A bare integer literal adopts
  the lane type when it fits.
- **Sema**: `vector_builtins/lane.rs::build_lane_insert`.
- **Codegen**: `vector_builtins/lanes/insert.rs::lower_insert`.

## See also

- [`../vec-types.md`](../vec-types.md) — supported `(elem, lanes)` shapes

Samples: `tests/samples/compile_pass/simd/lane_extract.axle` and
`tests/samples/compile_pass/simd/withlane_roundtrip.axle` (both spellings, end
to end); `tests/samples/compile_fail/simd/lane_index_dynamic.axle` and
`tests/samples/compile_fail/simd/lane_index_out_of_range.axle` (the index
refusals).

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A lane index known only at run time (`v[i]` with a variable `i`) | not built, by design: sema requires a const-folded index and refuses the rest with **E0716**; LLVM's `extractelement` would accept a runtime index, so the refusal is a sema decision | `vector_builtins/lane.rs::validate_lane_index` |
