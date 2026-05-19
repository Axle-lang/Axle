# LLVM metadata — `!tbaa` + `!range` + `!invariant.load` + `!nonnull` + `!prof` + fast-math

`hir_codegen/optimization/metadata/{tbaa,range_md,invariant_md,nonnull_md,branch_weights,align_md}.rs` — `!node` metadata attached to LLVM instructions. Fast-math is an *intrinsic flag* (lives in `optimization/intrinsics/fast_math.rs`) but listed here because it ships with the same kind of "stamp on the instruction" feel.

## `!tbaa` (Type-Based Alias Analysis)

`optimization/metadata/tbaa.rs` — on every typed `load`/`store`. Lets LLVM prove two loads can't alias (different types).

TBAA tree:
```
root
├── axle_i8 / axle_i16 / axle_i32 / axle_i64
├── axle_f32 / axle_f64
├── axle_bool / axle_char
├── axle_ptr (all pointer variants collapse here)
└── (per-struct nodes — future, see roadmap)
```

Gain: 5-10% on array-heavy code, up to 30% on SIMD-able code.

## `!range` (known bounds)

`optimization/metadata/range_md.rs` — on loads with statically proven bounds:
- Bool loads: `!{i8 0, i8 2}`
- RTTI class_id loads: `!{i32 0, i32 N+1}` where N is the class count
- Induction bounds: `!{i32 0, i32 max+1}` when computed by `bounds::infer`

LLVM eliminates redundant checks (`if (b > 2)` when `b` is bool, e.g.).

## `!invariant.load`

`optimization/metadata/invariant_md.rs` — on loads of immutable objects:
- RTTI class_id (never mutated post-allocation)
- String globals (constants in `.rodata`)
- Vtable entries (future, gated on virtual dispatch wired)

LLVM can hoist these loads out of loops.

## `!nonnull`

`optimization/metadata/nonnull_md.rs` — on loads whose result value is guaranteed non-null. Computed from type (same rules as `pointer_is_nonnull` in [`attrs-param.md`](attrs-param.md)).

## `!prof` — branch weights

`optimization/metadata/branch_weights.rs` — on `br` / `switch` when hints exist:
- Heuristic: `if (err != null)` → low-prob to else (error path = cold)
- `for-of-range`: back-edge probability `(N-1)/N`

LLVM uses for scheduling (cold path placement outside hot loop).

## Fast-math flags

`optimization/intrinsics/fast_math.rs` — on `fadd` / `fmul` / `fdiv` / `fsub` in numerically pure scopes:
- `nnan`, `ninf`, `nsz`, `arcp`, `contract`, `afn`, `reassoc`

Emitted for ops in `@fast_math`-marked fns. Not default — would break programs depending on strict IEEE 754.

## See also

- [`overview.md`](overview.md)
- [`attrs-param.md`](attrs-param.md) — `nonnull` attribute (complement to !nonnull metadata)
- [`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md) — bounds inference feeding !range
