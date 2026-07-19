//! TBAA alias classification: the per-`HirType` leaf key and the
//! single-slot struct-field predicate.
//!
//! Pure classification — no LLVM state, no codegen carrier. The metadata
//! node cache lives in [`super::tree`]; the layout glue in [`super::plan`].

use axle_common::abi::llvm_md;
use axle_hir::HirType;

/// Discriminant key over `HirType` reduced to its alias class —
/// every numeric width is its own class, every pointer-shaped HIR
/// (HeapOwned, HeapShared, HeapWeak, Borrow, ArenaRef, Nullable,
/// String, and the dynamic array `T[]` — a heap buffer reached by a
/// handle pointer) collapses onto `Ptr`. A static array `T[N]` is an
/// inline aggregate whose storage overlaps its own elements, so it
/// stays `Unknown` (a `Ptr` tag would falsely disjoin the whole-array
/// access from its element accesses) — the same treatment structs get.
///
/// A SIMD `Vec { elem, lanes }` collapses onto its **lane** class
/// (`f32x4` → `F32`), not onto a fresh disjoint class: a vector load
/// can legitimately overlap scalar loads of the same lane type in
/// memory (`f32x4` over a `f32[]`), so it must may-alias them — while
/// still being proven disjoint from unrelated primitives. Mirrors
/// clang's "vector aliases its element" TBAA rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum TbaaLeafKey {
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Bool,
    Char,
    Ptr,
    /// Fallback for anything we haven't classified — must never
    /// alias-share with another leaf, so loads carrying this tag
    /// effectively opt out of TBAA. Helper returns `None` for the
    /// caller to skip attachment entirely.
    Unknown,
}

impl TbaaLeafKey {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::I8 => llvm_md::TBAA_LEAF_I8,
            Self::I16 => llvm_md::TBAA_LEAF_I16,
            Self::I32 => llvm_md::TBAA_LEAF_I32,
            Self::I64 => llvm_md::TBAA_LEAF_I64,
            Self::F32 => llvm_md::TBAA_LEAF_F32,
            Self::F64 => llvm_md::TBAA_LEAF_F64,
            Self::Bool => llvm_md::TBAA_LEAF_BOOL,
            Self::Char => llvm_md::TBAA_LEAF_CHAR,
            Self::Ptr => llvm_md::TBAA_LEAF_PTR,
            Self::Unknown => llvm_md::TBAA_LEAF_UNKNOWN,
        }
    }

    pub(super) fn from_hir(ty: &HirType) -> Self {
        match ty {
            HirType::I8 => Self::I8,
            HirType::I16 => Self::I16,
            HirType::I32 => Self::I32,
            HirType::I64 => Self::I64,
            HirType::F32 => Self::F32,
            HirType::F64 => Self::F64,
            HirType::Bool => Self::Bool,
            HirType::Char => Self::Char,
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
            | HirType::Nullable(_)
            | HirType::String => Self::Ptr,
            // The dynamic array `T[]` is a handle pointer into a
            // separate heap region (distinct from its elements, which
            // carry their own leaf) — sound to share the `Ptr` class.
            // A static `T[N]` overlaps its elements, so it is excluded.
            HirType::Array {
                size: axle_hir::ArraySize::Dynamic,
                ..
            } => Self::Ptr,
            // A SIMD vector aliases scalar accesses of its lane type, so
            // it takes the lane's leaf (never `Ptr` — a `Vec` is a value,
            // not a pointer). Lanes are always scalar primitives, so this
            // recursion terminates on a concrete leaf (or `Unknown`).
            HirType::Vec { elem, .. } => Self::from_hir(elem),
            _ => Self::Unknown,
        }
    }
}

/// One physical field of a struct laid out for its struct-path TBAA
/// descriptor: its single-slot alias leaf and its exact byte offset.
#[derive(Debug, Clone, Copy)]
pub(super) struct FieldDesc {
    pub(super) leaf: TbaaLeafKey,
    pub(super) offset: u64,
}

/// The alias leaf of a struct field that occupies **exactly one**
/// scalar / pointer LLVM slot, or `None` when the field is an inline
/// aggregate (or any shape whose storage is not a single scalar slot).
///
/// This is intentionally stricter than [`TbaaLeafKey::from_hir`]: a
/// struct-path descriptor must name every physical field by a leaf
/// whose extent is a single slot at a single offset, so a SIMD `Vec`,
/// a static array, a tuple, a `Range`, a tagged `Nullable<scalar>`, or
/// an inline user struct — all multi-slot inline aggregates — return
/// `None`, forcing the whole enclosing struct to opt out of path-aware
/// TBAA. Every pointer-shaped field lowers to one opaque `ptr` slot
/// (`HirTypeMapper::map`), including `String` and the dynamic array
/// `T[]` (both a single heap-buffer pointer).
pub(super) fn field_leaf(ty: &HirType) -> Option<TbaaLeafKey> {
    use HirType::*;
    Some(match ty {
        I8 => TbaaLeafKey::I8,
        I16 => TbaaLeafKey::I16,
        I32 => TbaaLeafKey::I32,
        I64 => TbaaLeafKey::I64,
        F32 => TbaaLeafKey::F32,
        F64 => TbaaLeafKey::F64,
        Bool => TbaaLeafKey::Bool,
        Char => TbaaLeafKey::Char,
        HeapOwned(_)
        | HeapShared(_)
        | HeapWeak(_)
        | Borrow(_)
        | ArenaRef(_, _)
        | String
        | Ptr(_)
        | Function(_) => TbaaLeafKey::Ptr,
        // A `Nullable` over a pointer-shaped inner lowers to one opaque
        // `ptr` (the null pointer is the sentinel). A `Nullable<scalar>`
        // lowers to a tagged `{ i1, T }` two-slot struct, so it is an
        // inline aggregate — excluded below.
        Nullable(inner) if !inner.is_tagged_nullable_inner() => TbaaLeafKey::Ptr,
        Array {
            size: axle_hir::ArraySize::Dynamic,
            ..
        } => TbaaLeafKey::Ptr,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `Unknown` HIR type opts out of TBAA entirely — no metadata
    /// is attached, so the value is conservatively assumed to alias
    /// everything.
    #[test]
    fn unknown_type_is_skipped() {
        assert!(matches!(
            TbaaLeafKey::from_hir(&HirType::Unit),
            TbaaLeafKey::Unknown
        ));
    }

    /// A SIMD `Vec` takes its lane's alias class — `f32x4` shares the
    /// `F32` leaf (so it may-alias scalar `f32` accesses, sound for a
    /// vector load over a `f32[]`) while staying distinct from an
    /// unrelated lane class (`i32`). A `Vec` must never collapse onto
    /// `Ptr` (it is a value, not a pointer) or `Unknown` (that would
    /// forfeit the disjointness win against other primitives).
    #[test]
    fn vec_takes_lane_alias_class() {
        let f32x4 = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 4,
            signed: true,
        };
        let i32x8 = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 8,
            signed: true,
        };
        assert_eq!(
            TbaaLeafKey::from_hir(&f32x4),
            TbaaLeafKey::from_hir(&HirType::F32),
            "f32x4 must share the f32 lane leaf"
        );
        assert_ne!(
            TbaaLeafKey::from_hir(&f32x4),
            TbaaLeafKey::from_hir(&i32x8),
            "distinct lane types stay distinct classes"
        );
        assert!(
            !matches!(
                TbaaLeafKey::from_hir(&f32x4),
                TbaaLeafKey::Ptr | TbaaLeafKey::Unknown
            ),
            "a Vec must not collapse onto Ptr or Unknown"
        );
    }

    /// `field_leaf` accepts single-slot scalar / pointer fields (so a
    /// struct of them earns a path-aware descriptor) and rejects every
    /// inline aggregate (SIMD `Vec`, static array, tuple, `Range`,
    /// tagged `Nullable<scalar>`) — those force the whole struct back to
    /// the flat scheme rather than risk a mis-described multi-slot field.
    #[test]
    fn field_leaf_accepts_scalars_rejects_aggregates() {
        assert_eq!(field_leaf(&HirType::I32), Some(TbaaLeafKey::I32));
        assert_eq!(field_leaf(&HirType::Bool), Some(TbaaLeafKey::Bool));
        assert_eq!(field_leaf(&HirType::String), Some(TbaaLeafKey::Ptr));
        assert_eq!(
            field_leaf(&HirType::HeapOwned(Box::new(HirType::I32))),
            Some(TbaaLeafKey::Ptr),
        );
        assert_eq!(
            field_leaf(&HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(
                HirType::I32
            ))))),
            Some(TbaaLeafKey::Ptr),
            "nullable over a pointer is a single opaque ptr slot",
        );
        // Inline aggregates — must opt the struct out.
        assert_eq!(
            field_leaf(&HirType::Nullable(Box::new(HirType::I32))),
            None,
            "nullable over a scalar is a tagged two-slot struct",
        );
        assert_eq!(
            field_leaf(&HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
                signed: true,
            }),
            None,
        );
        assert_eq!(
            field_leaf(&HirType::Array {
                elem: Box::new(HirType::I32),
                size: axle_hir::ArraySize::Static(8),
            }),
            None,
        );
        assert_eq!(
            field_leaf(&HirType::Tuple(vec![HirType::I32, HirType::I32])),
            None,
        );
    }
}
