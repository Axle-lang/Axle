# SIMD vector types — `Vec<elem, lanes>`

## HIR shape

```rust
pub enum HirType {
    // ...
    Vec { elem: Box<HirType>, lanes: u32 },
}
```

Lives in `axle_hir::ty::HirType`. The boxed inner `elem` is always a
numeric scalar (`I8` / `I16` / `I32` / `I64` / `F32` / `F64`); the
restriction is enforced by [`parse_simd_vec_name`](#parser-rule) at the
type-resolution boundary and by `VectorElem::from_hir_type` at the
dispatch boundary, so the rest of the pipeline can treat the `Vec`
arm as `(numeric elem, lane count)` without re-checking.

## Lane elem + shape — `axle_hir::expr::vector_op`

A pair of tiny `Copy + Eq + Hash` types accompany every SIMD op so
the enclosing `HirCallTarget::VectorBuiltin { shape, op }` stays
hash-friendly even though `HirType` is `PartialEq`-only.

```rust
pub enum VectorElem { I8, I16, I32, I64, F32, F64 }

pub struct VectorShape {
    pub elem:  VectorElem,
    pub lanes: u32,
}
```

`VectorElem` helpers used across sema / codegen / runtime:

| Method | Purpose |
|---|---|
| `bits()` | Lane width (`I8 → 8`, `F64 → 64`, …) |
| `name()` | Canonical source-level scalar name (`"i8"`, `"f32"`, …). Single source of truth — sema diagnostics, LLVM intrinsic mangling (`llvm.fma.v8f32`), and runtime trampoline symbols (`__axle_simd_fma_f32x8`) all read it from here |
| `vec_type_name(lanes)` | User-facing `"f32x8"` spelling (just `format!("{}x{}", name(), lanes)`) |
| `is_float()` / `is_integer()` | Float vs integer lane predicate |
| `to_hir_type()` / `from_hir_type(&HirType)` | Round-trip with the scalar arm of `HirType` |

`VectorShape` helpers:

| Method | Purpose |
|---|---|
| `new(elem, lanes)` | Const constructor |
| `vec()` | Build the matching `HirType::Vec { Box<elem.to_hir_type()>, lanes }` |
| `name()` | `"f32x8"` (composed from `elem.name()` + `lanes`) |
| `matches_vec(&HirType)` | `true` when the argument is exactly `Vec<elem, lanes>` of this shape — used by every sema validator |
| `integer_mask()` | The integer-lane shape paired with this value-lane shape (`f32xN ↔ i32xN`, `f64xN ↔ i64xN`, integer shapes return themselves) — used by `select`'s mask validator |

## Parser rule

```rust
// crates/axle_sema/src/hir_builder/types/mod.rs
pub(crate) fn parse_simd_vec_name(name: &str) -> Option<HirType>
```

Splits a name on the rightmost `'x'` and accepts the pair when:

1. The trailing component parses as a non-zero `u32` lane count.
2. The leading component is one of the six recognised scalars
   (`i8` / `i16` / `i32` / `i64` / `f32` / `f64`).
3. The product `scalar_bits × lanes` is one of **64, 128, 256, 512**.

Anything else returns `None` (and the caller falls through to its
normal name resolution chain, eventually emitting `E0014 Undefined
type` if the name doesn't resolve elsewhere).

The 64/128/256/512 total-bit-width gate is what restricts the type
universe to LLVM's natural vector register widths — no `f32x3`, no
`i64x5`, no `f32x32`. The legal shapes derived from the gate:

| Total | f32 | f64 | i8 | i16 | i32 | i64 |
|---|---|---|---|---|---|---|
| 64 bits | `f32x2` | — | `i8x8` | `i16x4` | `i32x2` | — |
| 128 bits | `f32x4` | `f64x2` | `i8x16` | `i16x8` | `i32x4` | `i64x2` |
| 256 bits | `f32x8` | `f64x4` | `i8x32` | `i16x16` | `i32x8` | `i64x4` |
| 512 bits | `f32x16` | `f64x8` | `i8x64` | `i16x32` | `i32x16` | `i64x8` |

The lane-elem ↔ register-width table is **not stored in code** —
codegen materialises whichever shape sema accepted; LLVM legalises
unsupported targets (e.g. emitting a split `<8xfloat>` pair when
the host lacks AVX).

## Codegen — `<lanes x elem>` materialisation

Codegen never builds vector LLVM types ad-hoc. Every site goes
through `HirTypeMapper::map(&HirType::Vec)`, which calls
`inkwell::types::VectorType::vec_type(elem_ty, lanes)`. The
`vector_builtins::vec_llvm_ty` helper is the single entry point used
by every per-op lowering — it routes through the mapper and panics
the build (`internal_err(VECTOR_BUILTIN_BAD_LANE_TYPE)`) if the
mapped type is somehow not a vector type.

## Pretty-printing

- Sema `pretty_type` renders `Vec { f32, 8 }` as `"f32x8"`.
- LSP `hover::format_type` uses the same spelling, so hover-over of a
  `let v : f32x8 = …` binding shows `f32x8`, not `Vec<f32, 8>`.

## Errors

The vector type itself does not mint dedicated diagnostics; type
mismatches on operands surface through **E0001** (the generic shape
mismatch family — e.g. `arithmetic_non_numeric` for cross-shape
arith). Method-dispatch failures route through the **E0714-E0718**
family — see [`builtins.md`](builtins.md) §"Errors".

## See also

- [`builtins.md`](builtins.md) — the operations on `Vec<elem, lanes>`
- [`vector-arith.md`](vector-arith.md) — `a + b` shape rules
- [`target-features.md`](target-features.md) — which lane widths the host can execute
