# SIMD builtins — `splat` / `load` / `store` / `fma` / `sum` / `max` / `min` / `select` / `shuffle`

> **STATUS** : ✅ shipped. Sema dispatch + codegen lowering for every method, plus vector arithmetic (`a + b`, `a * b`, …) and the literal-list constructor `f32x8(...)`. Cmp (`a > b → mask`) remains future work.

## Surface API

Every vector type (`f32x4`, `f32x8`, `i32x4`, …) exposes the same set of static methods. The receiver shape decides the LLVM intrinsic family — float lanes route to `llvm.fma.*` / `llvm.vector.reduce.fadd.*` / `llvm.vector.reduce.fmax.*`, integer lanes to `llvm.vector.reduce.add.*` / `llvm.vector.reduce.smax.*` etc.

```axle
// Broadcast a scalar to every lane.
let v : f64x4 = f64x4.splat(0.0);

// Literal-list constructor — exactly `lanes` args of the lane type.
let v : f64x4 = f64x4(1.0, 2.0, 3.0, 4.0);

// Typed `<lanes x elem>` load / store at `&buf[i]`, align=1.
let v : f64x4 = f64x4.load(buf, i);
f64x4.store(buf, i, v);

// Elementwise arithmetic (both operands must share `(elem, lanes)`).
let s : f64x4 = a + b;
let p : f64x4 = a * b;
let d : f64x4 = a - b;
let q : f64x4 = a / b;

// Fused multiply-add (float lanes only — E0718 on integer lanes).
let r : f64x4 = f64x4.fma(a, b, c);          // a * b + c

// Horizontal reductions to the lane scalar.
let total : f64 = f64x4.sum(v);
let hi    : f64 = f64x4.max(v);
let lo    : f64 = f64x4.min(v);

// Masked blend (mask is an integer-lane vector of the same lane count).
let blended : f64x4 = f64x4.select(mask, a, b);

// Lane permutation by a const-known index vector.
let rev : f64x4 = f64x4.shuffle(v, [3, 2, 1, 0]);
```

See [`vec-types.md`](vec-types.md) for the full list of supported `(elem, lanes)` shapes.

## Dispatch model

Sema routes both forms through one HIR variant:

```rust
HirCallTarget::VectorBuiltin {
    elem: VectorElem,   // i8/i16/i32/i64/f32/f64
    lanes: u32,         // 2 / 4 / 8 / 16
    op:   VectorOp,     // Splat / Load / Store / Fma / Sum /
                        // Max  / Min  / Select / Shuffle /
                        // LiteralConstruct
}
```

Detection at the call site:

| Source | Sema entry | Module |
|---|---|---|
| `Tx<L>.method(args)` | `dispatch::calls::method_call` | `vector_builtin::try_vector_method` |
| `Tx<L>(args...)` (literal-list) | `dispatch::calls::free_function::function_call` | `vector_builtin::try_vector_construct` |
| `vec ⊕ vec` (arith) | `expr::binary::arith::check` | inline `is_numeric_or_deferred` + matching-shape rule |

Lowering lives in `axle_codegen::hir_codegen::vector_builtins` — one helper per `VectorOp`, each going through the central `HirTypeMapper` to obtain the `<lanes x elem>` LLVM vector type.

## Errors

| Code | Trigger |
|---|---|
| **E0714** | Unknown method on a vector type (`f32x8.frobnicate()`). |
| **E0715** | Wrong number of arguments (`f32x8.fma(a, b)`). |
| **E0716** | Argument type doesn't match the expected signature. |
| **E0717** | Literal-list constructor lane count mismatch (`f32x8(1.0, 2.0)`). |
| **E0718** | FMA / float-only op invoked on an integer-lane vector. |

## Constraints

- **No implicit broadcasting.** `f64x4 + 1.0` is rejected (E0001 via the arith mismatch path); use `f64x4.splat(1.0)` explicitly.
- **No implicit lane-shape conversion.** `f64x4 + f64x2` is rejected.
- **f32 lane literals require careful typing.** Axle currently rejects implicit `f64 → f32` narrowing and has no `0.0f32` literal — float-lane work is easiest in `f64xN` until the literal suffix lands.

## See also

- [`vec-types.md`](vec-types.md)
- [`auto-vectorize.md`](auto-vectorize.md)
- `tests/samples/compile_pass/simd/` for working samples (splat / fma / sum, load / store / reduce, full dot product).
