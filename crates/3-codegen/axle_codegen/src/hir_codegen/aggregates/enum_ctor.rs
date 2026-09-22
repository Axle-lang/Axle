//! `Enum::Variant(payload…)` construction — building the inline
//! tagged-union value `{ tag, storage }`.
//!
//! Sema stamps the variant index, discriminant, and (type-checked) payload
//! expressions; codegen only transcribes: alloca the enum value, zero the
//! union, store the discriminant into the tag field, and store each payload
//! field into the variant's slice of the shared `storage` union (addressed by
//! GEPing the variant's field struct off the storage pointer — opaque pointers
//! make the reinterpret a no-op). The union's field layout is taken from the
//! variant's DECLARED field types (`HirTypeDef::Enum`) — the same single source
//! the read path (`expr::match_enum`) destructures through, so a payload offset
//! cannot drift between construction and matching. A nullary variant of a
//! payload-bearing enum routes here with an empty payload: the alloca is zeroed
//! and only the tag is written.

use axle_hir::{HirExpr, TypeId};

use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::types::Repr;

use super::VariantSelector;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Lower an `EnumCtor`: evaluate the payload operands, then materialise the
/// `{ tag, storage }` value.
pub(in crate::hir_codegen) fn enum_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
    variant: VariantSelector,
    payload: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let mut values = Vec::with_capacity(payload.len());
    for arg in payload {
        values.push(cg.lower_expr(arg)?);
    }
    build_enum_value(cg, enum_ty, variant, &values)
}

/// Build a `{ tag, storage }` enum value from the already-lowered payload
/// field values. A nullary variant of a payload-bearing enum arrives here with
/// an empty `payload` and writes only the tag.
///
/// `variant` is the sema-stamped selector — the same type and the same pair
/// the read path (`expr::match_enum`) matches on, so the write and read sides
/// of the inline union name one variant by construction. Its `discriminant` is
/// the real tag value written into the tag field, not a re-derivation key.
fn build_enum_value<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
    variant: VariantSelector,
    payload: &[Value<'ctx>],
) -> Result<Value<'ctx>, CodegenError> {
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let tag_ty = enum_st
        .field(0)
        .and_then(Repr::as_int)
        .ok_or_else(|| internal_err(msg::enum_backing_not_int(enum_ty)))?;

    let slot = cg.entry_slot(enum_st.into(), labels::LL_ENUM_CTOR_ALLOCA)?;
    // A nullary variant of a payload-bearing enum writes only the tag, so the
    // shared `storage` union is left indeterminate without this. Zero it before
    // the tag write so the value's padding/inactive-variant bytes are
    // deterministic (matches `struct_init`'s memset); elides for a zero-sized
    // enum struct (a payload-free enum is a bare tag).
    cg.emit_memset_zero(slot.ptr(), enum_st)?;
    let tag_ptr = cg
        .ir()
        .struct_gep(enum_st, slot.ptr(), 0, labels::LL_ENUM_TAG_GEP)?;
    // `const_exact` refuses a discriminant the backing width cannot hold rather
    // than truncating it: this is the side that decides what the tag word
    // *contains*, so a sema/layout disagreement about the width has to surface
    // here or nowhere. The read path (`expr::match_enum`) builds its comparison
    // constant through `const_bits(.., SignFill::Zeroed)` instead — a different
    // door for a different question. It is not deciding the value, it is
    // reproducing the bit pattern this store left, and `discriminant as u64` is
    // already that pattern in full two's complement.
    cg.ir().store_at(
        tag_ptr,
        cg.ir()
            .const_exact(tag_ty, i128::from(variant.discriminant))?,
    )?;

    if !payload.is_empty() {
        let storage_ptr =
            cg.ir()
                .struct_gep(enum_st, slot.ptr(), 1, labels::LL_ENUM_PAYLOAD_GEP)?;
        // The union layout comes from `variant_payload_struct` — the single
        // shared derivation the read path (`expr::match_enum`) also GEPs
        // through — so a payload offset cannot drift between construction and
        // destructuring. The lowered payload value already carries the
        // declared field's LLVM type (sema type-checked the operand), so it
        // stores into the slot the read path loads back from without a width
        // coercion.
        let (variant_st, _field_tys) = super::variant_payload_struct(cg, enum_ty, variant.index)?;
        for (i, v) in payload.iter().enumerate() {
            let f_ptr = cg.ir().struct_gep(
                variant_st,
                storage_ptr.ptr(),
                i as u32,
                labels::LL_ENUM_FIELD_GEP,
            )?;
            cg.ir().store_at(f_ptr, *v)?;
        }
    }

    cg.ir()
        .load_at(slot, labels::LL_ENUM_CTOR_LOAD)
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirEnumVariant, HirExpr, HirExprKind, HirFunction, HirMatch, HirMatchArm,
        HirNodeId, HirPattern, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, LocalId,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::compile_hir_to_module;

    fn i32_expr(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    /// `enum E { Empty, Pair(i32) }`. Build a payload-bearing enum and a
    /// match scrutinee over it.
    fn enum_e(hir: &mut HirProgram) -> axle_hir::TypeId {
        hir.add_type(HirTypeDef::Enum {
            name: "E".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![
                HirEnumVariant {
                    name: "Empty".into(),
                    fields: vec![],
                    discriminant: 0,
                    span: Span::dummy(),
                },
                HirEnumVariant {
                    name: "Pair".into(),
                    fields: vec![HirType::I32],
                    discriminant: 1,
                    span: Span::dummy(),
                },
            ],
            span: Span::dummy(),
        })
    }

    /// Constructing `E::Pair(7)` and matching it back out (`E::Pair(x) => x`)
    /// must produce a verifiable module — the write path stores into the
    /// same declared-field layout the read path loads from, so the payload
    /// round-trips at the IR level (`verify`) instead of silently corrupting
    /// the payload offset on a layout-source drift.
    #[test]
    fn test_enum_ctor_match_payload_roundtrips() {
        let mut hir = HirProgram::new();
        let e_id = enum_e(&mut hir);

        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: 1,
                discriminant: 1,
                payload: vec![i32_expr(7)],
            },
        );

        let bound = LocalId::new(0);
        let arm = HirMatchArm {
            pattern: HirPattern::EnumVariant {
                enum_ty: e_id,
                variant_index: 1,
                discriminant: 1,
                bindings: vec![(0, bound)],
            },
            guard: None,
            body: HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(bound),
            ),
            span: Span::dummy(),
        };
        let wild = HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body: i32_expr(0),
            span: Span::dummy(),
        };
        let matched = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(ctor),
                arms: vec![arm, wild],
            }),
        );

        let f = HirFunction {
            name: "pick".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(matched)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        hir.push_function(f);

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module
            .verify()
            .unwrap_or_else(|e| panic!("enum ctor+match round-trip must verify: {}", e));
    }

    /// `enum E { A, B(i32) }` with **non-identity discriminants** — the
    /// payload variant sits at index 1 but carries discriminant 99. The
    /// ctor selects the union layout by the sema-stamped `variant_index`,
    /// not by searching for a variant whose discriminant equals the tag, so
    /// the constructed payload round-trips through a match that also selects
    /// by index. This locks the write/read symmetry: were the ctor to
    /// re-derive the variant from the discriminant, a future remapping where
    /// `discriminant != index` would diverge from the read path silently.
    #[test]
    fn test_enum_ctor_selects_layout_by_index_not_discriminant() {
        let mut hir = HirProgram::new();
        let e_id = hir.add_type(HirTypeDef::Enum {
            name: "E".into(),
            backing: HirType::I32,
            implements: Vec::new(),
            methods: Vec::new(),
            variants: vec![
                HirEnumVariant {
                    name: "A".into(),
                    fields: vec![],
                    discriminant: 7,
                    span: Span::dummy(),
                },
                HirEnumVariant {
                    name: "B".into(),
                    fields: vec![HirType::I32],
                    discriminant: 99,
                    span: Span::dummy(),
                },
            ],
            span: Span::dummy(),
        });

        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: 1,
                discriminant: 99,
                payload: vec![i32_expr(42)],
            },
        );
        let bound = LocalId::new(0);
        let arm = HirMatchArm {
            pattern: HirPattern::EnumVariant {
                enum_ty: e_id,
                variant_index: 1,
                discriminant: 99,
                bindings: vec![(0, bound)],
            },
            guard: None,
            body: HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Local(bound),
            ),
            span: Span::dummy(),
        };
        let wild = HirMatchArm {
            pattern: HirPattern::Wildcard,
            guard: None,
            body: i32_expr(0),
            span: Span::dummy(),
        };
        let matched = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(ctor),
                arms: vec![arm, wild],
            }),
        );
        let f = HirFunction {
            name: "pick".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(matched)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        hir.push_function(f);

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap_or_else(|e| {
            panic!(
                "enum ctor with non-identity discriminant must verify: {}",
                e
            )
        });
    }

    /// A nullary variant of a payload-bearing enum must zero the union
    /// before writing the tag (parity with `struct_init`'s memset), so the
    /// inactive-variant storage bytes are deterministic — not a leftover of
    /// the alloca's indeterminate value. Asserts the `store … zeroinitializer`.
    #[test]
    fn test_enum_ctor_nullary_variant_memsets_storage() {
        let mut hir = HirProgram::new();
        let e_id = enum_e(&mut hir);

        // `E::Empty` is a nullary variant of a payload-bearing enum, so it
        // routes through `EnumCtor` with an empty payload — returned so the
        // value (and its zeroing store) stays live.
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: 0,
                discriminant: 0,
                payload: vec![],
            },
        );
        let f = HirFunction {
            name: "mk".into(),
            return_type: HirType::User(e_id),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(ctor)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        hir.push_function(f);

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.ir_text();
        assert!(
            ir.contains("zeroinitializer"),
            "nullary-variant ctor must zero the enum storage union — IR was:\n{}",
            ir,
        );
    }
}
