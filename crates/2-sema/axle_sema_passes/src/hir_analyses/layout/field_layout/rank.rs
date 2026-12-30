//! Alignment ranking — a coarse, target-independent proxy for what LLVM
//! will align each field to.
//!
//! Pipeline role: the ordering input the packing half of
//! [`super`] hands the layout solver. Entry: a field's `HirType`. Exit: a
//! rank in bytes.
//!
//! **A rank is good enough to sort by and not to measure with.** A
//! mis-ranked field produces a layout that is merely less dense — codegen
//! emits whatever order the slots say, and every access maps through the
//! same table — so this may be approximate where the exact answer belongs
//! to the target's ABI. The *offsets* a program can write down come from
//! that ABI instead — the target's own datalayout, read at the codegen
//! boundary through `AbiLayout`.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::program::{HirProgram, HirTypeDef};

use crate::hir_analyses::field_inline;

/// The alignment rank of one *field* of `host`, by declaration index.
///
/// Differs from [`align_rank`] on the one shape whose type no longer describes
/// its storage: a field `field_inline` folded into its parent is a `%T.Child`
/// sitting in the struct, not the pointer `HeapOwned<Child>` still spells. That
/// is why this pass runs after that one — ranking a folded child as a pointer
/// sorts the packing against a width the field does not have.
pub(super) fn field_rank(
    program: &HirProgram,
    host: TypeId,
    index: FieldIndex,
    ty: &HirType,
) -> u8 {
    if field_inline::is_inlined(program, host, index) {
        if let HirType::HeapOwned(inner) = ty {
            if let HirType::User(child) = inner.as_ref() {
                return type_rank(program, *child, 0);
            }
        }
    }
    align_rank(program, ty, 0)
}

/// A coarse alignment rank in bytes: what LLVM will want this field aligned to.
///
/// Every pointer-shaped type ranks 8 because that is what it lowers to,
/// whatever it points at. The match names every variant so a new type must be
/// ranked on purpose; a mis-rank only costs density, never correctness.
fn align_rank(program: &HirProgram, ty: &HirType, depth: u8) -> u8 {
    match ty {
        HirType::I8 | HirType::U8 | HirType::Bool => 1,
        HirType::I16 | HirType::U16 => 2,
        HirType::I32 | HirType::U32 | HirType::F32 | HirType::Char => 4,
        // A statically-sized inline array is aligned to its element, not to a
        // pointer: `i8[16]` is a 16-byte field wanting 1-byte alignment, and
        // ranking it 8 would push a genuinely 8-aligned neighbour behind it.
        HirType::Array { elem, size } if !matches!(size, ArraySize::Dynamic) => {
            align_rank(program, elem, depth)
        }
        // A vector is aligned to its whole width, not to its lane: LLVM gives
        // `<8 x float>` 32-byte alignment. Ranked 8 — the pointer default — it
        // sorted level with an `i64` and LLVM inserted the padding the packing
        // was supposed to remove.
        HirType::Vec { elem, lanes, .. } => vector_rank(align_rank(program, elem, depth), *lanes),
        // A struct stored by value is aligned to its widest field, which may be
        // 1. Ranked 8 it displaced fields that genuinely need eight bytes, so
        // the packing lost to the order it replaced. (A class-typed `User` is a
        // pointer — `HirTypeDef::param_abi_is_pointer` — and falls through.)
        HirType::User(id) => type_rank(program, *id, depth),
        // A window narrows the values, not the storage: ranked as its base.
        HirType::Bounded { base, .. } => align_rank(program, base, depth),
        HirType::I64
        | HirType::U64
        | HirType::F64
        | HirType::Unit
        | HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => POINTER_RANK,
    }
}

/// What a `HirType::User(id)` field is aligned to: its widest member for a
/// by-value struct, a pointer for everything else (a class, an exception, a
/// trait — all reference types).
///
/// Bounded by [`MAX_RANK_DEPTH`] rather than by a cycle check. A struct cannot
/// contain itself by value, so the recursion terminates on any well-formed
/// program; the cap is there because this pass runs on programs that are not
/// yet known to be well-formed, and a rank that gives up is a fatter layout
/// where a stack overflow is a dead compiler.
fn type_rank(program: &HirProgram, id: TypeId, depth: u8) -> u8 {
    if depth >= MAX_RANK_DEPTH {
        return POINTER_RANK;
    }
    match program.types.iter().find(|(t, _)| *t == id).map(|(_, d)| d) {
        Some(HirTypeDef::Struct { fields, .. }) => fields
            .iter()
            .map(|f| align_rank(program, &f.ty, depth + 1))
            .max()
            .unwrap_or(1),
        _ => POINTER_RANK,
    }
}

/// The alignment LLVM gives `<lanes x elem>`: the next power of two at or above
/// the vector's byte width, capped so the rank stays a plausible alignment
/// rather than an arbitrarily large number that would sort every other field
/// behind a wide vector for no gain.
fn vector_rank(elem_rank: u8, lanes: u32) -> u8 {
    let bytes = u32::from(elem_rank).saturating_mul(lanes).max(1);
    let rounded = bytes.next_power_of_two().min(u32::from(MAX_VECTOR_RANK));
    rounded as u8
}

/// What a pointer lowers to, and the rank every unnamed variant takes.
const POINTER_RANK: u8 = 8;

/// Ceiling on a vector's alignment rank — the widest vector ABI in play.
const MAX_VECTOR_RANK: u8 = 64;

/// How far [`type_rank`] follows a by-value struct chain before giving up and
/// answering `POINTER_RANK`.
const MAX_RANK_DEPTH: u8 = 8;

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::naming::Visibility;

    use axle_hir::program::HirField;

    use super::*;

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.to_string(),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }
    }

    /// An empty program, for the ranks that consult no type table.
    fn no_types() -> HirProgram {
        HirProgram::default()
    }

    /// Rank one type in a program with no user types.
    fn rank(ty: &HirType) -> u8 {
        align_rank(&no_types(), ty, 0)
    }

    /// A program holding one `struct` under `TypeId(0)`, so a by-value `User`
    /// field has something to be ranked against.
    fn program_with_struct(fields: Vec<HirField>) -> HirProgram {
        let mut p = HirProgram::default();
        p.types.push((
            TypeId::new(0),
            HirTypeDef::Struct {
                name: "Inner".into(),
                fields,
                traits: Vec::new(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span: Span::dummy(),
            },
        ));
        p
    }

    /// An inline array ranks by its element, not as a pointer — otherwise a
    /// 16-byte `i8[16]` would displace a field that genuinely needs 8-byte
    /// alignment and the packing would lose to the order it replaced.
    #[test]
    fn test_align_rank_reads_an_inline_array_through_its_element() {
        let inline = HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Static(16),
        };
        assert_eq!(rank(&inline), 1);
        let dynamic = HirType::Array {
            elem: Box::new(HirType::I8),
            size: ArraySize::Dynamic,
        };
        assert_eq!(rank(&dynamic), 8, "a dynamic array is a pointer");
    }

    /// Pointer-shaped and unnamed types rank widest, which is the direction
    /// that costs density rather than correctness.
    #[test]
    fn test_align_rank_treats_every_reference_as_pointer_wide() {
        assert_eq!(rank(&HirType::String), 8);
        assert_eq!(rank(&HirType::I64), 8);
        assert_eq!(rank(&HirType::F64), 8);
        assert_eq!(
            rank(&HirType::HeapOwned(Box::new(HirType::I8))),
            8,
            "a pointer to a byte is still a pointer"
        );
    }

    /// A vector is aligned to its whole width. Ranked as a pointer it sorted
    /// level with an `i64`, and LLVM then inserted exactly the padding this
    /// pass exists to remove.
    #[test]
    fn test_align_rank_reads_a_vector_at_its_full_width() {
        let v8xf32 = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 8,
        };
        assert_eq!(rank(&v8xf32), 32, "<8 x float> is 32-byte aligned");
        let v4xi32 = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 4,
        };
        assert_eq!(rank(&v4xi32), 16);
        // A lane count that is not a power of two still rounds up to one.
        let v3xi32 = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 3,
        };
        assert_eq!(rank(&v3xi32), 16);
    }

    /// A vector wider than any ABI alignment is capped rather than allowed to
    /// grow without bound — a rank is a sort key, not a byte count.
    #[test]
    fn test_align_rank_caps_an_enormous_vector() {
        let huge = HirType::Vec {
            elem: Box::new(HirType::I64),
            lanes: 1024,
        };
        assert_eq!(rank(&huge), MAX_VECTOR_RANK);
    }

    /// A `struct` stored by value is aligned to its widest member, which may be
    /// one byte. Ranked as a pointer it displaced fields that genuinely need
    /// eight, and the packing lost to the order it replaced.
    #[test]
    fn test_align_rank_reads_a_by_value_struct_through_its_widest_field() {
        let narrow = program_with_struct(vec![field("a", HirType::I8), field("b", HirType::I8)]);
        assert_eq!(align_rank(&narrow, &HirType::User(TypeId::new(0)), 0), 1);
        let wide = program_with_struct(vec![field("a", HirType::I8), field("b", HirType::F64)]);
        assert_eq!(align_rank(&wide, &HirType::User(TypeId::new(0)), 0), 8);
    }

    /// A `User` the type table does not hold — a class, a trait, or a type this
    /// pass ran before — ranks as a pointer, the direction that costs density.
    #[test]
    fn test_align_rank_treats_an_unknown_user_type_as_a_pointer() {
        assert_eq!(rank(&HirType::User(TypeId::new(7))), POINTER_RANK);
    }

    /// The depth cap answers `POINTER_RANK` rather than recursing forever. A
    /// well-formed program cannot build a by-value cycle, but this pass runs on
    /// programs not yet known to be well-formed, and a fatter layout beats a
    /// dead compiler.
    #[test]
    fn test_type_rank_gives_up_at_the_depth_cap() {
        let p = program_with_struct(vec![field("a", HirType::I8)]);
        assert_eq!(
            type_rank(&p, TypeId::new(0), MAX_RANK_DEPTH),
            POINTER_RANK,
            "at the cap the answer is the conservative one, not a deeper walk"
        );
    }
}
