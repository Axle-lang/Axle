//! `HirStmtKind::DropEnumPayload` lowering — tag-keyed teardown of a
//! payload-bearing enum local's owning fields at scope exit.
//!
//! The enum value is an inline value-type union (`{ tag, storage }`), so
//! there is no allocation to free — only the owned resources a variant's
//! payload holds (today: `string` fields, via `axle_string_free`). Codegen
//! loads the tag, `switch`es on the discriminant, and in the matched
//! variant's block frees each owning field read out of the shared storage.
//! Variants with no owning field fall through the `switch` default.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn};
use crate::labels;
use axle_hir::{HirType, HirTypeDef, LocalId, TypeId};
use inkwell::types::BasicTypeEnum;
use inkwell::AddressSpace;

/// One owning variant of an enum: its discriminant, the LLVM types of its
/// payload fields (for the variant-struct GEP), and the indices of the
/// fields that own a resource to free.
type OwningVariant<'ctx> = (i64, Vec<BasicTypeEnum<'ctx>>, Vec<u32>);

pub(in crate::hir_codegen) fn lower_drop_enum_payload(
    cg: &mut ProgramCodegen,
    local: LocalId,
    enum_ty: TypeId,
) -> Result<(), CodegenError> {
    // Variants carrying ≥1 owning field; nothing to do when every variant
    // is plain-old-data (the cleanup stmt should not have been inserted,
    // but tolerate it).
    let owning = collect_owning_variants(cg, enum_ty)?;
    if owning.is_empty() {
        return Ok(());
    }

    let slot_ptr = cg.resolve_local(local, ctx_hint::LOAD)?.as_alloca()?;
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

    // Tag + storage pointer, materialised in the current block (which the
    // switch will terminate). The storage pointer dominates every case.
    let tag_ptr = cg
        .mcg
        .builder
        .build_struct_gep(enum_st, slot_ptr, 0, labels::LL_ENUM_TAG_GEP)?;
    let tag = cg
        .mcg
        .builder
        .build_load(tag_ty, tag_ptr, labels::LL_ENUM_TAG)?
        .into_int_value();
    let storage_ptr =
        cg.mcg
            .builder
            .build_struct_gep(enum_st, slot_ptr, 1, labels::LL_ENUM_PAYLOAD_GEP)?;

    let entry_bb = cg
        .mcg
        .builder
        .get_insert_block()
        .ok_or_else(|| internal_err(msg::DROP_ENUM_NO_BLOCK))?;
    let cur_fn = cg.current_function()?;
    let cont_bb = cg
        .context
        .append_basic_block(cur_fn, labels::LL_DROP_ENUM_CONT);
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());

    let mut cases = Vec::with_capacity(owning.len());
    for (disc, field_tys, owning_idx) in &owning {
        let case_bb = cg
            .context
            .append_basic_block(cur_fn, labels::LL_DROP_ENUM_CASE);
        cg.mcg.builder.position_at_end(case_bb);
        let variant_st = cg.context.struct_type(field_tys, false);
        for &fi in owning_idx {
            let f_ptr = cg.mcg.builder.build_struct_gep(
                variant_st,
                storage_ptr,
                fi,
                labels::LL_ENUM_FIELD_GEP,
            )?;
            let sv = cg
                .mcg
                .builder
                .build_load(ptr_ty, f_ptr, labels::LL_ENUM_PAYLOAD_LOAD)?;
            RuntimeCall::new(
                cg,
                axle_common::abi::symbol::STRING_FREE,
                RuntimeReturn::Void,
            )
            .arg_ptr(sv.into_pointer_value())
            .build(labels::LL_FFI_STR_FREE_CALL)?;
        }
        cg.mcg.builder.build_unconditional_branch(cont_bb)?;
        // Invariant: the discriminant is non-negative and fits the tag
        // width (sema assigns enum discriminants in `[0, 2^width)` — the
        // same convention the construction side, `aggregates::enum_ctor`,
        // and the match side, `expr::match_enum`, write/read the tag
        // with). `sign_extend = false` therefore reproduces the exact
        // tag value the active variant stored; a switch case keyed on it
        // matches the stored tag and the variant's owning fields are
        // freed. A negative or over-wide discriminant would desync the
        // case from the stored tag and leak the variant's `string`
        // fields — but that is an upstream invariant breach, not a
        // representable enum here.
        cases.push((tag_ty.const_int(*disc as u64, false), case_bb));
    }

    cg.mcg.builder.position_at_end(entry_bb);
    cg.mcg.builder.build_switch(tag, cont_bb, &cases)?;
    cg.mcg.builder.position_at_end(cont_bb);
    Ok(())
}

/// Variants holding ≥1 owning field: `(discriminant, field LLVM types,
/// owning-field indices)`. Today the only owning payload is `string`.
fn collect_owning_variants<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
) -> Result<Vec<OwningVariant<'ctx>>, CodegenError> {
    let HirTypeDef::Enum { variants, .. } = cg.hir.type_def(enum_ty) else {
        return Err(internal_err(msg::scoped_path_not_enum(enum_ty)));
    };
    let mut out = Vec::new();
    for v in variants {
        let owning_idx: Vec<u32> = v
            .fields
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(t, HirType::String))
            .map(|(i, _)| i as u32)
            .collect();
        if owning_idx.is_empty() {
            continue;
        }
        let field_tys = v
            .fields
            .iter()
            .map(|t| cg.mcg.type_mapper.map(t))
            .collect::<Result<Vec<_>, _>>()?;
        out.push((v.discriminant, field_tys, owning_idx));
    }
    Ok(out)
}
