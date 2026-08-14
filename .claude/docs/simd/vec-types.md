# SIMD vector types — `Vec<elem, lanes>`

## HIR shape

```rust
pub enum HirType {
    // ...
    Vec { elem: Box<HirType>, lanes: u32, signed: bool },
}
```

Lives in `axle_hir::ty::HirType`. The boxed inner `elem` is always a
numeric scalar (`I8` / `I16` / `I32` / `I64` / `F32` / `F64`) and
carries only the *bit* type; `signed` distinguishes the unsigned lanes
(`u8x16` and `i8x16` both carry `elem = I8`, differing only in
`signed`). Axle has no unsigned scalar, so an unsigned lane's scalar
surface is its signed-width counterpart (`u8` lane ↔ `i8` scalar);
`signed` selects the unsigned LLVM op where it differs (`umax`/`smax`,
`udiv`/`sdiv`, …). The numeric-elem restriction is enforced by
[`parse_simd_vec_name`](#parser-rule) at the type-resolution boundary
and by `VectorShape::from_vec_type` at the dispatch boundary, so the
rest of the pipeline treats the `Vec` arm as `(numeric elem, lane
count, signedness)` without re-checking.

## Lane elem + shape — `axle_hir::expr::vector_op`

A pair of tiny `Copy + Eq + Hash` types accompany every SIMD op so
the enclosing `HirCallTarget::VectorBuiltin { shape, op }` stays
hash-friendly even though `HirType` is `PartialEq`-only.

```rust
pub enum VectorElem { I8, I16, I32, I64, U8, U16, U32, U64, F32, F64 }

pub struct VectorShape {
    pub elem:  VectorElem,
    pub lanes: u32,
}
```

`VectorElem` helpers used across sema / codegen / runtime:

| Method | Purpose |
|---|---|
| `bits()` | Lane width (`I8 → 8`, `F64 → 64`, …) |
| `name()` | User-facing source-level scalar name (`"i8"`, `"u8"`, `"f32"`, …) — sema diagnostics + the `vec_type_name` spelling |
| `bit_tag()` | LLVM bit-type tag for intrinsic / runtime-symbol mangling (`llvm.fma.v8f32`, `llvm.vector.reduce.umax.v16i8`). Unsigned lanes mangle as their signed width (`u8 → "i8"`) — LLVM integer types are sign-agnostic |
| `is_signed()` | `false` for `u8` … `u64`; `true` for signed ints + floats. Picks `smax`/`umax`, `sdiv`/`udiv`, … |
| `vec_type_name(lanes)` | User-facing `"f32x8"` spelling (just `format!("{}x{}", name(), lanes)`) |
| `is_float()` / `is_integer()` | Float vs integer lane predicate |
| `to_hir_type()` | The lane's signed *bit* type (`U8 → I8`); signedness lives on `HirType::Vec.signed` |
| `from_hir_type_signed(&HirType, signed)` | Recover the lane kind from bit type + signedness flag |

`VectorShape` helpers:

| Method | Purpose |
|---|---|
| `new(elem, lanes)` | Const constructor |
| `vec()` | Build the matching `HirType::Vec { Box<elem.to_hir_type()>, lanes, signed: elem.is_signed() }` |
| `from_vec_type(&HirType)` | Inverse of `vec()` — recover the shape from a `Vec` type, reading its `signed` flag |
| `name()` | `"f32x8"` / `"u8x16"` (composed from `elem.name()` + `lanes`) |
| `matches_vec(&HirType)` | `true` when the argument is exactly this shape (lane kind incl. signedness + lane count) — used by every sema validator |
| `integer_mask()` | The integer-lane shape paired with this value-lane shape (`f32xN ↔ i32xN`, `f64xN ↔ i64xN`; integer shapes, signed or unsigned, map to the signed int of the same width) — used by `select`'s mask validator |

## Parser rule

```rust
// crates/2-sema/axle_sema/src/hir_builder/types/names.rs
pub(crate) fn parse_simd_vec_name(name: &str) -> Option<HirType>
```

Splits a name on the rightmost `'x'` and accepts the pair when:

1. The trailing component parses as a non-zero `u32` lane count.
2. The leading component is one of the ten recognised scalars —
   the six signed/float (`i8` / `i16` / `i32` / `i64` / `f32` / `f64`)
   plus the four unsigned (`u8` / `u16` / `u32` / `u64`). A `u*` lane
   builds `Vec { elem: I<bits>, …, signed: false }`.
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

Each integer shape has an unsigned twin at the same widths (`u8x16`,
`u16x8`, `u32x4`, `u64x2`, …) — same LLVM vector type, differing only
in the op the lane signedness selects (`umax`/`smax`, `udiv`/`sdiv`).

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
- The LSP's `render::render_type` delegates straight to that `pretty_type`,
  so hover over a `let v : f32x8 = …` binding shows `f32x8`, not
  `Vec<f32, 8>` — one spelling, not two that can drift.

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

## L'alignement d'un `load` / `store` indexé

Un `Tx<L>.load(buf, i)` porte l'alignement de l'**élément**, pas du vecteur :
l'index est libre, donc l'adresse est `base + i·sizeof(elem)` et le seul
alignement garanti est `gcd(align(base), sizeof(elem))`. Pour `f64x8` cela
donne `align 8`.

`align 64` — l'alignement réel quand l'index est un multiple du nombre de voies
(`f64x8.load(buf, c * 8)`, la forme de `simd_sort` et celle qu'`auto_vectorize`
produit par construction) — demanderait :

- une passe `hir_analyses::index_divisibility`, réseau de congruences
  `⊤ / MultipleOf(NonZeroU32) / ⊥`, jointure = pgcd, sur l'index d'un
  `VectorBuiltin{Load|Store}`. Deux producteurs : le `c * 8` écrit à la main
  (un `Mul(local, IntLiteral)`, prouvable en un match) et
  `hir_passes::auto_vectorize`, qui connaît son propre pas et peut stamper
  `MultipleOf(lanes)` en réécrivant la boucle ;
- le champ dans `CallSiteFacts` (`expr/call_effect.rs`) — le groupe boxé de
  faits **par site** — et non sur `HirCallTarget::VectorBuiltin`, qui décrit la
  cible ;
- côté codegen `align = min(elem_align · témoin, lanes · sizeof(elem))`.

**Ce n'est pas fait, et la mesure dit pourquoi.** Sur la cible mesurée le gain
est `vmovaps` au lieu de `vmovups` — identiques sur adresse alignée depuis Sandy
Bridge, zéro cycle. En face : un réseau, une ligne d'ordonnancement, un champ
HIR et une obligation de soundness dont l'échec est un `SIGSEGV`, pas un
ralentissement. À rouvrir si une cible strict-align est livrée, ou si un profil
montre une pénalité de ligne de cache sur la boucle vectorielle.
