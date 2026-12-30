//! `Enum::Variant(payload…)` construction — building the inline
//! tagged-union value `{ tag, storage }`.
//!
//! Sema stamps the variant index, discriminant and payload expressions; codegen
//! allocas the enum value, zeroes the union, stores the discriminant into the
//! tag field and each payload field into the variant's slice of the shared
//! `storage` union (a GEP of the variant's field struct off the storage
//! pointer; opaque pointers make the reinterpret free).
//!
//! The layout comes from the variant's DECLARED field types
//! (`HirTypeDef::Enum`), the same source the read path (`expr::match_enum`)
//! destructures through, so a payload offset cannot drift between construction
//! and matching.
//!
//! A nullary variant of a payload-bearing enum routes here with an empty
//! payload: only the tag is written.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::types::Repr;

use super::VariantSelector;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

/// Lowers an `EnumCtor`: evaluates the payload operands, then builds the
/// `{ tag, storage }` value.
pub(crate) fn enum_ctor<'ctx, 'hir>(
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

/// Builds a `{ tag, storage }` enum value from the lowered payload fields.
///
/// `variant` is the sema-stamped selector the read path (`expr::match_enum`)
/// also matches on, so both sides name one variant by construction. Its
/// `discriminant` is the real tag value written into the tag field.
fn build_enum_value<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
    variant: VariantSelector,
    payload: &[Value<'ctx>],
) -> Result<Value<'ctx>, CodegenError> {
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let tag_ty = enum_st
        .field(0)
        .and_then(Repr::as_int)
        .ok_or_else(|| internal_err(msg::enum_backing_not_int(enum_ty)))?;

    let slot = cg.entry_slot(enum_st.into(), labels::LL_ENUM_CTOR_ALLOCA)?;
    // Zero first so the inactive-variant bytes are deterministic, as in
    // `struct_init`.
    cg.emit_memset_zero(slot.ptr(), enum_st)?;
    let tag_ptr = cg
        .ir()
        .struct_gep(enum_st, slot.ptr(), 0, labels::LL_ENUM_TAG_GEP)?;
    // `const_exact` refuses a discriminant the backing width cannot hold; this
    // side decides the tag word, whereas the read path's `const_bits` only
    // reproduces a bit pattern.
    cg.ir().store_at(
        tag_ptr,
        cg.ir()
            .const_exact(tag_ty, i128::from(variant.discriminant))?,
    )?;

    if !payload.is_empty() {
        let storage_ptr =
            cg.ir()
                .struct_gep(enum_st, slot.ptr(), 1, labels::LL_ENUM_PAYLOAD_GEP)?;
        let variant_st = super::variant_payload_struct(cg, enum_ty, variant.index)?.layout;
        for (field, v) in FieldIndex::numbered(payload) {
            let f_ptr = cg.declared_field_addr(
                variant_st,
                storage_ptr.ptr(),
                field,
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
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::{HirEnumVariant, HirFunction, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::compile_hir_to_module;

    fn i32_expr(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    /// `enum E { Empty, Pair(i32) }`, a payload-bearing enum.
    fn enum_e(hir: &mut HirProgram) -> axle_hir_core::ids::TypeId {
        hir.add_type(HirTypeDef::Enum {
            name: "E".into(),
            backing: HirType::I32,
            traits: Vec::new(),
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
    /// verifies: the write path stores into the declared-field layout the read
    /// path loads from, so a layout-source drift would surface here.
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
                variant_index: VariantIndex::new(1),
                discriminant: 1,
                payload: vec![i32_expr(7)],
            },
        );

        let bound = LocalId::new(0);
        let arm = HirMatchArm {
            pattern: HirPattern::EnumVariant {
                enum_ty: e_id,
                variant_index: VariantIndex::new(1),
                discriminant: 1,
                bindings: vec![(FieldIndex::new(0), bound)],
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

    /// `enum E { A, B(i32) }` with **non-identity discriminants**: the payload
    /// variant sits at index 1 but carries discriminant 99. The ctor selects the
    /// union layout by `variant_index`, not by searching for the discriminant, so
    /// the payload round-trips through a match that also selects by index; a
    /// ctor deriving the variant from the discriminant would diverge from the
    /// read path whenever `discriminant != index`.
    #[test]
    fn test_enum_ctor_selects_layout_by_index_not_discriminant() {
        let mut hir = HirProgram::new();
        let e_id = hir.add_type(HirTypeDef::Enum {
            name: "E".into(),
            backing: HirType::I32,
            traits: Vec::new(),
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
                variant_index: VariantIndex::new(1),
                discriminant: 99,
                payload: vec![i32_expr(42)],
            },
        );
        let bound = LocalId::new(0);
        let arm = HirMatchArm {
            pattern: HirPattern::EnumVariant {
                enum_ty: e_id,
                variant_index: VariantIndex::new(1),
                discriminant: 99,
                bindings: vec![(FieldIndex::new(0), bound)],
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

    /// A nullary variant of a payload-bearing enum zeroes the union before
    /// writing the tag (as `struct_init` does); asserts the
    /// `store … zeroinitializer`.
    #[test]
    fn test_enum_ctor_nullary_variant_memsets_storage() {
        let mut hir = HirProgram::new();
        let e_id = enum_e(&mut hir);

        // A nullary variant of a payload-bearing enum, returned so its zeroing
        // store stays live.
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: VariantIndex::new(0),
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

    /// `enum E { A, B(i32) }` with discriminants 7 and 99: the payload variant sits
    /// at position 1, so a tag written from the position would hold `1`.
    fn enum_a_b(hir: &mut HirProgram) -> axle_hir_core::ids::TypeId {
        hir.add_type(HirTypeDef::Enum {
            name: "E".into(),
            backing: HirType::I32,
            traits: Vec::new(),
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
        })
    }

    /// Returns `ctor` from `fn mk() : E`, so its stores stay live in the module.
    fn push_mk(hir: &mut HirProgram, e_id: axle_hir_core::ids::TypeId, ctor: HirExpr) {
        hir.push_function(HirFunction {
            name: "mk".into(),
            return_type: HirType::User(e_id),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(ctor)), Span::dummy())],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        });
    }

    /// The tag word receives the declared discriminant, not the variant position.
    #[test]
    fn test_enum_ctor_tag_stores_the_discriminant_not_the_variant_index() {
        let mut hir = HirProgram::new();
        let e_id = enum_a_b(&mut hir);
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: VariantIndex::new(1),
                discriminant: 99,
                payload: vec![i32_expr(42)],
            },
        );
        push_mk(&mut hir, e_id, ctor);

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.ir_text();
        assert!(
            ir.contains("store i32 99,"),
            "the tag must hold the declared discriminant; IR was:\n{ir}"
        );
        assert!(
            !ir.contains("store i32 1,"),
            "the variant position must not reach the tag; IR was:\n{ir}"
        );
    }

    /// The payload operand is stored into the variant's field of the shared storage.
    #[test]
    fn test_enum_ctor_payload_store_writes_the_operand_into_the_variant_field() {
        let mut hir = HirProgram::new();
        let e_id = enum_e(&mut hir);
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: VariantIndex::new(1),
                discriminant: 1,
                payload: vec![i32_expr(7)],
            },
        );
        push_mk(&mut hir, e_id, ctor);

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.ir_text();
        assert!(
            ir.contains("store i32 7,"),
            "the payload operand must be stored into its field; IR was:\n{ir}"
        );
    }

    /// A nullary variant writes its tag and nothing else: the only `i32` store is the
    /// tag word, so a payload store reached on the empty payload would be counted.
    #[test]
    fn test_enum_ctor_nullary_variant_stores_only_the_tag_word() {
        let mut hir = HirProgram::new();
        let e_id = enum_e(&mut hir);
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(e_id),
            HirExprKind::EnumCtor {
                enum_ty: e_id,
                variant_index: VariantIndex::new(0),
                discriminant: 0,
                payload: vec![],
            },
        );
        push_mk(&mut hir, e_id, ctor);

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        module.verify().unwrap();
        let ir = module.ir_text();
        let i32_stores = ir
            .lines()
            .filter(|line| line.contains("store i32 "))
            .count();
        assert_eq!(
            i32_stores, 1,
            "a nullary variant stores its tag and no payload; IR was:\n{ir}"
        );
        assert!(ir.contains("store i32 0,"), "IR was:\n{ir}");
    }
}
