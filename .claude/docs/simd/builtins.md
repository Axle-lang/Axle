# SIMD builtins — `splat` / `load` / `store` / `fma` / `sum` / `max` / `min` / `select` / `shuffle`

> **STATUS** : PARTIAL. LLVM machinery (intrinsics, type lowering, name parsing) is in place. **Missing**: `f32x8.fma(a, b, c)` method surface on the sema side.

## Target API

```axle
let v : f32x8 = f32x8.splat(0.0);
let v : f32x8 = f32x8(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0);

let v : f32x8 = f32x8.load(data, i);
f32x8.store(data, i, v);

let c : f32x8 = a + b;
let c : f32x8 = a * b;
let c : f32x8 = f32x8.fma(a, b, c);

let mask : i32x8 = a > b;
let result : f32x8 = f32x8.select(mask, a, b);

let sum : f32 = v.sum();
let max : f32 = v.max();

let v2 : f32x8 = v.shuffle([7, 6, 5, 4, 3, 2, 1, 0]);
```

## Missing to ship

1. **Sema dispatch** for `f32x8.method(args)` — `HirCallTarget::VectorBuiltin { ty, op }`
2. **`BuiltinId` variants**: F32x8Fma / Load / Store / Splat / Sum / Max / Min / Select / Shuffle
3. **Sample tests**: `dot_product.axle` end-to-end
4. **Codegen helpers**: splat, load/store, sum (reduce.fadd), max/min (reduce.fmax/fmin), select, shuffle

`simd::build_vec_fma` is in place for FMA.

## See also

- [`vec-types.md`](vec-types.md)
- [`auto-vectorize.md`](auto-vectorize.md)
