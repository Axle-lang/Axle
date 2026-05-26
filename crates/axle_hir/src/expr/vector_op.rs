//! Vector builtin op classifier (`VectorOp`) + lane element kind
//! (`VectorElem`).
//!
//! These two tiny enums live on
//! [`super::call_target::HirCallTarget::VectorBuiltin`]. Keeping them
//! `Copy + Eq + Hash` lets the enclosing `HirCallTarget` stay
//! collection-key-friendly even though [`crate::ty::HirType`] is
//! `PartialEq`-only (the `Vec` payload only ever wraps a numeric
//! scalar, so a restricted `VectorElem` is both safer and cheaper).
//!
//! See [`crate::expr::call_target`] for how the variant fits into
//! the call-target enum, and the sema `vector_builtin` dispatch
//! module for the surface-syntax → variant rules.
//!
//! # Spec
//!
//! `.claude/docs/simd/builtins.md` lists the user-facing API:
//! `f32x8.splat(0.0)`, `.load(arr, i)`, `.store(arr, i, v)`,
//! `.fma(a, b, c)`, `v.sum()`, `v.max()`, `v.min()`,
//! `f32x8.select(mask, a, b)`, `v.shuffle([…])`, and the literal-list
//! constructor `f32x8(1.0, 2.0, …)`. Each maps to one variant of
//! [`VectorOp`].

/// Numeric lane kind allowed for SIMD vectors. Mirrors the scalar
/// arm of [`crate::ty::HirType`] but restricted to the six types
/// `parse_simd_vec_name` accepts (`i8` / `i16` / `i32` / `i64` /
/// `f32` / `f64`). `Copy` + `Eq` + `Hash` so the enclosing
/// `HirCallTarget` stays trivially derivable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorElem {
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
}

impl VectorElem {
    /// Bit width of a single lane.
    pub fn bits(self) -> u32 {
        match self {
            VectorElem::I8 => 8,
            VectorElem::I16 => 16,
            VectorElem::I32 | VectorElem::F32 => 32,
            VectorElem::I64 | VectorElem::F64 => 64,
        }
    }

    /// Canonical source-level name of the lane scalar — `"i8"`,
    /// `"f32"`, etc. Used by:
    /// - sema diagnostics composing the `<elem>x<lanes>` form
    ///   (`f32x8`, `i64x2`, …);
    /// - codegen as the suffix tag for LLVM intrinsic mangling
    ///   (`llvm.fma.v8f32`, `llvm.vector.reduce.fadd.v4f64`);
    /// - the runtime SIMD-dispatch trampoline symbols
    ///   (`__axle_simd_fma_f32x8`).
    ///
    /// Centralising this single mapping kills three downstream
    /// duplicates that diverged independently — `elem_name`
    /// (sema), `elem_symbol_tag` and `scalar_tag_for` (codegen).
    pub fn name(self) -> &'static str {
        match self {
            VectorElem::I8 => "i8",
            VectorElem::I16 => "i16",
            VectorElem::I32 => "i32",
            VectorElem::I64 => "i64",
            VectorElem::F32 => "f32",
            VectorElem::F64 => "f64",
        }
    }

    /// Pretty user-facing vector type name — `"f32x8"`, `"i64x2"`.
    /// Same content the spec uses in `.claude/docs/simd/`.
    pub fn vec_type_name(self, lanes: u32) -> String {
        format!("{}x{}", self.name(), lanes)
    }

    /// `true` for `f32` / `f64`.
    pub fn is_float(self) -> bool {
        matches!(self, VectorElem::F32 | VectorElem::F64)
    }

    /// `true` for `i8` / `i16` / `i32` / `i64`.
    pub fn is_integer(self) -> bool {
        !self.is_float()
    }

    /// Project to the equivalent [`crate::ty::HirType`] scalar.
    pub fn to_hir_type(self) -> crate::ty::HirType {
        match self {
            VectorElem::I8 => crate::ty::HirType::I8,
            VectorElem::I16 => crate::ty::HirType::I16,
            VectorElem::I32 => crate::ty::HirType::I32,
            VectorElem::I64 => crate::ty::HirType::I64,
            VectorElem::F32 => crate::ty::HirType::F32,
            VectorElem::F64 => crate::ty::HirType::F64,
        }
    }

    /// Inverse of [`to_hir_type`] — `None` for non-numeric or
    /// non-primitive types.
    pub fn from_hir_type(ty: &crate::ty::HirType) -> Option<Self> {
        use crate::ty::HirType;
        match ty {
            HirType::I8 => Some(VectorElem::I8),
            HirType::I16 => Some(VectorElem::I16),
            HirType::I32 => Some(VectorElem::I32),
            HirType::I64 => Some(VectorElem::I64),
            HirType::F32 => Some(VectorElem::F32),
            HirType::F64 => Some(VectorElem::F64),
            HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }
}

/// SIMD builtin operation. Each variant has a fixed arity and a
/// fixed result shape derived from `(elem, lanes)` at the call site:
///
/// | Op | Args | Result |
/// |----|------|--------|
/// | `Splat` | `(scalar: elem)` | `Vec<elem, lanes>` |
/// | `Load` | `(buf: elem[], idx: i64)` | `Vec<elem, lanes>` |
/// | `Store` | `(buf: elem[], idx: i64, v: Vec<elem, lanes>)` | `Unit` |
/// | `Fma` | `(a, b, c: Vec<elem, lanes>)` | `Vec<elem, lanes>` (float only) |
/// | `Sum` | `(v: Vec<elem, lanes>)` (receiver) | `elem` |
/// | `Max` | `(v: Vec<elem, lanes>)` (receiver) | `elem` |
/// | `Min` | `(v: Vec<elem, lanes>)` (receiver) | `elem` |
/// | `Select` | `(mask: Vec<int_lanewidth, lanes>, a, b: Vec<elem, lanes>)` | `Vec<elem, lanes>` |
/// | `Shuffle` | `(v: Vec<elem, lanes>, indices: i32[lanes])` | `Vec<elem, lanes>` |
/// | `LiteralConstruct` | `lanes × elem` scalars | `Vec<elem, lanes>` |
///
/// `Sum` / `Max` / `Min` take the receiver as their single argument
/// (built by sema; the receiver isn't physically a separate slot at
/// the AST level since the dispatch is `v.sum()`, but at HIR level
/// the receiver becomes `args[0]` for uniformity).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorOp {
    /// `Tx<L>.splat(v)` — broadcast scalar to every lane.
    Splat,
    /// `Tx<L>.load(buf, i)` — typed vector load at `&buf[i]`.
    Load,
    /// `Tx<L>.store(buf, i, v)` — typed vector store at `&buf[i]`.
    Store,
    /// `Tx<L>.fma(a, b, c) = a * b + c` — float lanes only.
    Fma,
    /// `v.sum()` — horizontal reduce-add.
    Sum,
    /// `v.max()` — horizontal reduce-max.
    Max,
    /// `v.min()` — horizontal reduce-min.
    Min,
    /// `Tx<L>.select(mask, a, b)` — masked blend.
    Select,
    /// `v.shuffle(indices)` — permute lanes by compile-time index array.
    Shuffle,
    /// `Tx<L>(v0, v1, …, v{L-1})` — literal-list constructor.
    LiteralConstruct,
}

impl VectorOp {
    /// `true` when the op writes to memory (codegen must NOT treat
    /// the call as side-effect-free).
    pub fn has_side_effect(self) -> bool {
        matches!(self, VectorOp::Store)
    }

    /// `true` when the op is restricted to floating-point lanes
    /// (`Fma`).
    pub fn requires_float(self) -> bool {
        matches!(self, VectorOp::Fma)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::HirType;

    #[test]
    fn elem_roundtrip_through_hir_type() {
        for e in [
            VectorElem::I8,
            VectorElem::I16,
            VectorElem::I32,
            VectorElem::I64,
            VectorElem::F32,
            VectorElem::F64,
        ] {
            let t = e.to_hir_type();
            assert_eq!(VectorElem::from_hir_type(&t), Some(e));
        }
    }

    #[test]
    fn elem_bits_match_widths() {
        assert_eq!(VectorElem::I8.bits(), 8);
        assert_eq!(VectorElem::F32.bits(), 32);
        assert_eq!(VectorElem::F64.bits(), 64);
    }

    #[test]
    fn elem_from_non_numeric_is_none() {
        assert_eq!(VectorElem::from_hir_type(&HirType::Bool), None);
        assert_eq!(VectorElem::from_hir_type(&HirType::String), None);
        assert_eq!(VectorElem::from_hir_type(&HirType::Unit), None);
    }

    #[test]
    fn store_is_side_effecting_others_pure() {
        assert!(VectorOp::Store.has_side_effect());
        for op in [
            VectorOp::Splat,
            VectorOp::Load,
            VectorOp::Fma,
            VectorOp::Sum,
            VectorOp::Max,
            VectorOp::Min,
            VectorOp::Select,
            VectorOp::Shuffle,
            VectorOp::LiteralConstruct,
        ] {
            assert!(!op.has_side_effect(), "{:?}", op);
        }
    }

    #[test]
    fn only_fma_requires_float() {
        assert!(VectorOp::Fma.requires_float());
        for op in [
            VectorOp::Splat,
            VectorOp::Load,
            VectorOp::Store,
            VectorOp::Sum,
            VectorOp::Max,
            VectorOp::Min,
            VectorOp::Select,
            VectorOp::Shuffle,
            VectorOp::LiteralConstruct,
        ] {
            assert!(!op.requires_float(), "{:?}", op);
        }
    }
}
