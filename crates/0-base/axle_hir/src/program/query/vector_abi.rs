//! The instruction level a body is compiled for, and whether a value crosses a
//! call in a register whose width depends on that level.
//!
//! A vector wider than the 128-bit baseline is passed and returned in one
//! `ymm` register by a body compiled with AVX, in two `xmm` halves (or through
//! memory) by one compiled without it; a 512-bit one in one `zmm` by a body
//! compiled with AVX-512, in two `ymm` at v3 and four `xmm` at the baseline.
//! The IR type is the same on every side; the machine convention is not. A
//! call between bodies of two levels that carries such a value reads registers
//! the other side never wrote, so `hir_passes::simd_multiversion` keeps every
//! such call within one level.

use std::collections::HashSet;

use axle_common::limits;
use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorShape;

use crate::program::{HirProgram, HirTypeDef, TargetTier};

impl HirProgram {
    /// The level `id`'s body is compiled for: `X86V4` or `X86V3` for a copy
    /// `simd_multiversion` made, the build's for every other body. A function
    /// is in one set only.
    pub fn target_tier(&self, id: FunctionId) -> TargetTier {
        match (
            self.x86_v4_copies.contains(&id),
            self.x86_v3_copies.contains(&id),
        ) {
            (true, _) => TargetTier::X86V4,
            (false, true) => TargetTier::X86V3,
            (false, false) => TargetTier::Build,
        }
    }

    /// Whether a value of `ty`, passed or returned by value, holds a vector
    /// wider than `SIMD_BASELINE_LANE_BITS` — bare, or inside a struct, tuple,
    /// fixed array, range or nullable carried by value.
    ///
    /// Conservative toward refusing: an array of wide vectors answers `true`
    /// whatever its storage, and an unknown or erroneous type `false` only when
    /// it names no layout at all. An address (a class, a heap or arena handle,
    /// a borrow, a raw pointer, a trait object, a function value, a future) is
    /// one word at every level and answers `false`.
    pub fn passes_wide_vector(&self, ty: &HirType) -> bool {
        self.passes_vector_wider_than(ty, limits::SIMD_BASELINE_LANE_BITS)
    }

    /// Whether a value of `ty` holds a vector wider than the 256-bit width v3
    /// and v4 pass alike, in the same carriers and with the same conservatism as
    /// [`Self::passes_wide_vector`]. A 256-bit vector is one `ymm` at v3 and at
    /// v4 alike; a 512-bit one is the width where the two levels part.
    pub fn passes_avx512_vector(&self, ty: &HirType) -> bool {
        self.passes_vector_wider_than(ty, limits::SIMD_AVX2_LANE_BITS)
    }

    fn passes_vector_wider_than(&self, ty: &HirType, floor_bits: u32) -> bool {
        self.wide_vector_within(ty, floor_bits, &mut HashSet::new())
    }

    fn wide_vector_within(
        &self,
        ty: &HirType,
        floor_bits: u32,
        seen: &mut HashSet<TypeId>,
    ) -> bool {
        match ty {
            HirType::Vec { .. } => VectorShape::from_vec_type(ty)
                .and_then(VectorShape::bits)
                .is_none_or(|bits| bits > floor_bits),
            HirType::Tuple(shape) => shape
                .elems
                .iter()
                .any(|e| self.wide_vector_within(e, floor_bits, seen)),
            HirType::Array { elem, .. } | HirType::Nullable(elem) | HirType::Range(elem) => {
                self.wide_vector_within(elem, floor_bits, seen)
            }
            HirType::User(id) => self.struct_holds_wide_vector(*id, floor_bits, seen),

            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Bounded { .. }
            | HirType::Error => false,
        }
    }

    /// A struct is copied field by field into the call; a class, an exception
    /// and a trait are addresses, an enum its tag. `seen` stops a definition
    /// reached twice from being walked twice.
    fn struct_holds_wide_vector(
        &self,
        id: TypeId,
        floor_bits: u32,
        seen: &mut HashSet<TypeId>,
    ) -> bool {
        if !seen.insert(id) {
            return false;
        }

        match self.types.get(id.0 as usize).map(|(_, def)| def) {
            Some(HirTypeDef::Struct { fields, .. }) => fields
                .iter()
                .any(|field| self.wide_vector_within(&field.ty, floor_bits, seen)),
            // An enum's payload lives inline in its slot, so a variant's field
            // crosses the call the same way a struct's does.
            Some(HirTypeDef::Enum { variants, .. }) => variants
                .iter()
                .flat_map(|variant| &variant.fields)
                .any(|field| self.wide_vector_within(field, floor_bits, seen)),
            Some(HirTypeDef::Alias { target, .. }) => {
                self.wide_vector_within(target, floor_bits, seen)
            }
            Some(
                HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } | HirTypeDef::Trait { .. },
            )
            | None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::FunctionId;
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;

    use crate::program::{HirEnumVariant, HirField, HirProgram, HirTypeDef, TargetTier};

    fn vec(elem: HirType, lanes: u32) -> HirType {
        HirType::Vec {
            elem: Box::new(elem),
            lanes,
        }
    }

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.into(),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Public,
        }
    }

    fn structure(name: &str, fields: Vec<HirField>) -> HirTypeDef {
        HirTypeDef::Struct {
            name: name.into(),
            fields,
            implements: vec![],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: Span::dummy(),
        }
    }

    #[test]
    fn test_passes_wide_vector_splits_at_the_baseline_width() {
        let program = HirProgram::new();
        assert!(!program.passes_wide_vector(&vec(HirType::F32, 4)));
        assert!(!program.passes_wide_vector(&vec(HirType::F64, 2)));
        assert!(program.passes_wide_vector(&vec(HirType::F32, 8)));
        assert!(program.passes_wide_vector(&vec(HirType::F64, 4)));
        assert!(program.passes_wide_vector(&vec(HirType::I8, 32)));
    }

    /// A 256-bit vector is wide for the v3 split and not for the v4 one: only
    /// 512 bits and more part the two levels' registers.
    #[test]
    fn test_passes_avx512_vector_splits_at_512_bits() {
        let program = HirProgram::new();
        assert!(!program.passes_avx512_vector(&vec(HirType::F32, 4)));
        assert!(!program.passes_avx512_vector(&vec(HirType::F32, 8)));
        assert!(!program.passes_avx512_vector(&vec(HirType::I8, 32)));
        assert!(program.passes_avx512_vector(&vec(HirType::F32, 16)));
        assert!(program.passes_avx512_vector(&vec(HirType::I16, 32)));
        assert!(program.passes_avx512_vector(&HirType::Nullable(Box::new(vec(HirType::U32, 16)))));
        assert!(!program.passes_avx512_vector(&HirType::F64));
    }

    #[test]
    fn test_target_tier_reads_the_copy_sets_highest_first() {
        let mut program = HirProgram::new();
        let (v3, v4, original) = (FunctionId::new(1), FunctionId::new(2), FunctionId::new(3));
        program.set_x86_v3_copies([v3].into_iter().collect());
        program.set_x86_v4_copies([v4].into_iter().collect());
        assert_eq!(program.target_tier(v3), TargetTier::X86V3);
        assert_eq!(program.target_tier(v4), TargetTier::X86V4);
        assert_eq!(program.target_tier(original), TargetTier::Build);
    }

    #[test]
    fn test_passes_wide_vector_looks_through_by_value_carriers_only() {
        let program = HirProgram::new();
        let wide = vec(HirType::F32, 8);
        assert!(program.passes_wide_vector(&HirType::Nullable(Box::new(wide.clone()))));
        assert!(!program.passes_wide_vector(&HirType::HeapOwned(Box::new(wide.clone()))));
        assert!(!program.passes_wide_vector(&HirType::Ptr(Some(Box::new(wide)))));
        assert!(!program.passes_wide_vector(&HirType::F64));
        assert!(!program.passes_wide_vector(&HirType::Unit));
    }

    /// An enum's payload and an alias's target are carried by value like a
    /// struct's fields, so a wide vector inside either parts the convention.
    #[test]
    fn test_passes_wide_vector_looks_through_an_enum_and_an_alias() {
        let mut program = HirProgram::new();
        let wide = vec(HirType::F32, 8);
        let alias = program.add_type(HirTypeDef::Alias {
            name: "Wide".into(),
            target: wide.clone(),
            span: Span::dummy(),
        });
        assert!(
            program.passes_wide_vector(&HirType::User(alias)),
            "an alias crosses a call as the type it names"
        );

        let payload = program.add_type(HirTypeDef::Enum {
            name: "Payload".into(),
            backing: HirType::I32,
            variants: vec![
                HirEnumVariant {
                    name: "None".into(),
                    fields: vec![],
                    discriminant: 0,
                    span: Span::dummy(),
                },
                HirEnumVariant {
                    name: "Some".into(),
                    fields: vec![HirType::I32, wide],
                    discriminant: 1,
                    span: Span::dummy(),
                },
            ],
            implements: vec![],
            methods: vec![],
            span: Span::dummy(),
        });
        assert!(
            program.passes_wide_vector(&HirType::User(payload)),
            "an enum's payload is stored inline, so a wide variant crosses the call too"
        );
    }

    /// A struct is copied field by field into a call, so a wide vector inside
    /// one changes the register convention exactly as a bare one does. A
    /// struct's own cycle must not hide the vector reached through it: the
    /// walk's `seen` guard answers false for a revisited id, and the vector on
    /// the second member of the cycle must still be found.
    #[test]
    fn test_passes_wide_vector_looks_through_a_struct_and_survives_a_cycle() {
        let mut program = HirProgram::new();
        let carrier = program.add_type(structure(
            "Carrier",
            vec![field("n", HirType::I32), field("v", vec(HirType::F32, 8))],
        ));
        assert!(
            program.passes_wide_vector(&HirType::User(carrier)),
            "a 256-bit vector inside a by-value struct parts the two conventions"
        );
        assert!(
            !program.passes_avx512_vector(&HirType::User(carrier)),
            "a 256-bit vector passes alike at v3 and v4"
        );
        let narrow = program.add_type(structure("Narrow", vec![field("n", HirType::I32)]));
        assert!(!program.passes_wide_vector(&HirType::User(narrow)));

        // A ⇄ B, the wide vector only on B: found from A.
        let a = program.add_type(structure("A", vec![]));
        let b = program.add_type(structure(
            "B",
            vec![
                field("back", HirType::User(a)),
                field("v", vec(HirType::F32, 16)),
            ],
        ));
        program.set_type(a, structure("A", vec![field("next", HirType::User(b))]));
        assert!(program.passes_wide_vector(&HirType::User(a)));
        assert!(program.passes_avx512_vector(&HirType::User(a)));

        // A wider cycle with no vector at all terminates and answers false.
        let c = program.add_type(structure("C", vec![]));
        let d = program.add_type(structure("D", vec![field("back", HirType::User(c))]));
        program.set_type(c, structure("C", vec![field("next", HirType::User(d))]));
        assert!(!program.passes_wide_vector(&HirType::User(c)));
    }
}
