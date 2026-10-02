# SIMD — vector method dispatch and loop hints

The vector builtin dispatch errors and the `@vectorize` width gate.

## Vectorize loop hint (E0292)

| Code | Trigger |
|---|---|
| E0292 | `@vectorize(width: N)` requests a lane width the machine compiling the program cannot execute — `N` exceeds the host CPU's maximum lane count (the cap comes from the compiling machine, so `--target` does not move it). Raised by `vectorize_width_unsupported` in `error::msg::simd`; the hint suggests dropping the width or lowering it. |

## SIMD vector method dispatch (E0714-E0718)

Sema-time rejections at the surface call site for vector builtins. See [`../../simd/builtins.md`](../../simd/builtins.md) §"Error codes" for the per-shape detail.

| Code | Trigger |
|---|---|
| E0714 | Unknown method on a vector type (`f32x8.frobnicate()`), or the type-name spelling of an instance op (`f32x8.sum(v)` — call it on the value, `v.sum()`) |
| E0715 | Wrong number of arguments for a SIMD vector builtin (`a.fma(b)` — `fma` takes two operands) |
| E0716 | Argument type doesn't match the SIMD builtin's expected signature (`a.fma(b, 7)`), or a lane index (`v[k]` / `v.lane(k)` / `v.withLane(k, x)`) is outside `[0, lanes)` or non-const, or a shuffle index array entry (`v.shuffle([...])`) is outside `[0, 2·lanes)` |
| E0717 | Literal-list constructor lane count mismatch (`f32x8(1.0, 2.0)`) |
| E0718 | Lane-kind op on the wrong lane family — a float-only op (`fma`) on integer lanes; an integer-only op (`movemask`, `convert`, `laneMin`, `mulHigh`, …) on float lanes; `abs` on unsigned lanes; `dotPairs` on lanes with no signed pair sum; promotes the codegen-side lane-type invariant to a sema-time diagnostic |
| E0727 | Retired — `v.movemask()` above 32 lanes answers an `i64` |

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
