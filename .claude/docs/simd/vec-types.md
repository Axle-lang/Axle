# SIMD vector types — `f32x4` / `f32x8` / `i32x4` / etc.

> **STATUS** : ✅ shipped. Parsing, lowering, and the method surface are all live. See [`builtins.md`](builtins.md) for the available ops.

## Target types

```
// 128 bits (SSE2 — universal x86-64)
i32x4   f32x4   i64x2   f64x2   i16x8   i8x16

// 256 bits (AVX2)
i32x8   f32x8   i64x4   f64x4   i16x16  i8x32

// 512 bits (AVX-512)
i32x16  f32x16  i64x8   f64x8
```

## HIR shape

```rust
pub enum HirType {
    // ...
    Vec { elem: Box<HirType>, lanes: u32 },
}
```

Parsed by sema (`hir_builder::types::parse_simd_vec_name`). Codegen lowers to LLVM `<lanes x elem>` via `types.rs`.

## Pretty-printing

`pretty_type` (sema) + LSP `hover::format_type` render `Vec { f32, 8 }` as `f32x8`.

## Errors

- **E0290** — Vector type used outside numeric context
- **E0293** — `load` on insufficient-size array

## See also

- [`builtins.md`](builtins.md) — operations
- [`target-features.md`](target-features.md) — capabilities detection
