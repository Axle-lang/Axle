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

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirExpr, HirType, HirTypeDef, TypeId};
use inkwell::types::{BasicType, BasicTypeEnum};
use inkwell::values::BasicValueEnum;

/// Lower an `EnumCtor`: evaluate the payload operands, then materialise the
/// `{ tag, storage }` value.
pub(in crate::hir_codegen) fn enum_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
    variant_index: u32,
    discriminant: i64,
    payload: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let mut values = Vec::with_capacity(payload.len());
    for arg in payload {
        values.push(cg.lower_expr(arg)?);
    }
    build_enum_value(cg, enum_ty, variant_index, discriminant, &values)
}

/// Build a `{ tag, storage }` enum value with the given discriminant and
/// already-lowered payload field values. Shared by `EnumCtor` and the
/// nullary-variant leaf of a payload-bearing enum (empty `payload`).
///
/// `variant_index` is the sema-stamped selector for the union layout — the
/// same index the read path (`expr::match_enum`) uses — so the write and
/// read sides of the inline union agree by construction. `discriminant` is
/// the real tag value written into the tag field, not a re-derivation key.
pub(in crate::hir_codegen) fn build_enum_value<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
    variant_index: u32,
    discriminant: i64,
    payload: &[BasicValueEnum<'ctx>],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let BasicTypeEnum::IntType(tag_ty) = enum_st
        .get_field_type_at_index(0)
        .ok_or_else(|| internal_err(msg::enum_backing_not_int(enum_ty)))?
    else {
        return Err(internal_err(msg::enum_backing_not_int(enum_ty)));
    };

    let slot = cg.build_entry_alloca(enum_st.as_basic_type_enum(), labels::LL_ENUM_CTOR_ALLOCA)?;
    // A nullary variant of a payload-bearing enum writes only the tag, so the
    // shared `storage` union is left indeterminate without this. Zero it before
    // the tag write so the value's padding/inactive-variant bytes are
    // deterministic (matches `struct_init`'s memset); elides for a zero-sized
    // enum struct (a payload-free enum is a bare tag).
    cg.emit_memset_zero(slot, enum_st)?;
    let tag_ptr = cg
        .mcg
        .builder
        .build_struct_gep(enum_st, slot, 0, labels::LL_ENUM_TAG_GEP)?;
    cg.mcg
        .builder
        .build_store(tag_ptr, tag_ty.const_int(discriminant as u64, false))?;

    if !payload.is_empty() {
        let storage_ptr =
            cg.mcg
                .builder
                .build_struct_gep(enum_st, slot, 1, labels::LL_ENUM_PAYLOAD_GEP)?;
        // The union layout comes from the variant's DECLARED field types,
        // mapped to LLVM exactly as the read path (`expr::match_enum`'s
        // `variant_field_llvm_types`) does — one layout source, so a payload
        // offset cannot drift between construction and destructuring. The
        // lowered payload value already carries the declared field's LLVM type
        // (sema type-checked the operand), so it stores into the slot the read
        // path loads back from without a width coercion.
        let decl_field_tys = declared_variant_field_types(cg, enum_ty, variant_index)?;
        let field_tys: Vec<BasicTypeEnum<'ctx>> = decl_field_tys
            .iter()
            .map(|t| cg.mcg.type_mapper.map(t))
            .collect::<Result<_, _>>()?;
        let variant_st = cg.context.struct_type(&field_tys, false);
        for (i, v) in payload.iter().enumerate() {
            let f_ptr = cg.mcg.builder.build_struct_gep(
                variant_st,
                storage_ptr,
                i as u32,
                labels::LL_ENUM_FIELD_GEP,
            )?;
            cg.mcg.builder.build_store(f_ptr, *v)?;
        }
    }

    cg.mcg
        .builder
        .build_load(
            enum_st.as_basic_type_enum(),
            slot,
            labels::LL_ENUM_CTOR_LOAD,
        )
        .map_err(Into::into)
}

/// The DECLARED payload field types of the variant at `variant_index`,
/// in declaration order. This is the single layout source the read path
/// (`expr::match_enum::variant_field_llvm_types`) also derives by index
/// from `HirTypeDef::Enum`, so the write and read sides of the inline
/// union select through the same sema-stamped index and cannot drift.
fn declared_variant_field_types(
    cg: &ProgramCodegen,
    enum_ty: TypeId,
    variant_index: u32,
) -> Result<Vec<HirType>, CodegenError> {
    let HirTypeDef::Enum { variants, .. } = cg.hir.type_def(enum_ty) else {
        return Err(internal_err(msg::scoped_path_not_enum(enum_ty)));
    };
    variants
        .get(variant_index as usize)
        .map(|v| v.fields.clone())
        .ok_or_else(|| internal_err(msg::enum_variant_index_oor(enum_ty, variant_index)))
}

#[cfg(test)]
mod tests {
    use crate::hir_codegen::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirEnumVariant, HirExpr, HirExprKind, HirFunction, HirMatch, HirMatchArm,
        HirNodeId, HirPattern, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, LocalId,
    };
    use inkwell::context::Context;

    fn i32_expr(n: i64) -> HirExpr {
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

        let ctx = Context::create();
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

        let ctx = Context::create();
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

        let ctx = Context::create();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("zeroinitializer"),
            "nullary-variant ctor must zero the enum storage union — IR was:\n{}",
            ir,
        );
    }
}
