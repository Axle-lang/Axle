//! Runtime type information for `x is T` / `x !is T`.
//!
//! Each class struct ends with a hidden `__type_id : i32` slot
//! (appended by `decl_types::declare_all`). Allocation sites stamp
//! the slot with the class's `TypeId.0` immediately after the
//! constructor returns (`allocation::stamp_type_id` for direct
//! `new`; the spawn ctor thunk does the same when run on a worker).
//!
//! The check itself is fully unrolled at codegen time: for `x is C`
//! we collect the static set `{ C ∪ descendants_of(C) }` (walked
//! from the codegen `class_bases` index) and emit an `(tag == c1)
//! || (tag == c2) || …` chain. No runtime helper, no global table
//! — LLVM folds the chain into a switch / icmp+or sequence under
//! `-O1+`. Empty descendant set (no class declares the requested
//! type as base) collapses to a single comparison against the
//! exact id, mirroring the static `User as User` cast classifier.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::{invariant_md, range_md};
use crate::labels;
use axle_hir::{HirExpr, HirType, HirTypeDef, TypeId};
use inkwell::values::{BasicValueEnum, IntValue};
use inkwell::IntPredicate;

/// `expr is T` / `expr !is T` — load the receiver's runtime tag and
/// compare against the static descendant set of `against`.
pub(in crate::hir_codegen) fn type_check<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    expr: &HirExpr,
    against: TypeId,
    negated: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let recv_class = peel_class_id(&expr.ty)
        .ok_or_else(|| internal_err(msg::is_check_receiver_not_class(&expr.ty)))?;
    let receiver_st = cg
        .mcg
        .type_mapper
        .user_type(recv_class.0)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(recv_class)))?;
    let recv_field_count = match cg.hir.types.get(recv_class.0 as usize).map(|(_, d)| d) {
        Some(HirTypeDef::Class { fields, .. }) => fields.len(),
        _ => return Err(internal_err(msg::IS_CHECK_NON_CLASS_TYPEDEF)),
    };

    let recv_val = cg.lower_expr(expr)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_RECV_TMP)?;
    let tag_ptr = cg.mcg.builder.build_struct_gep(
        receiver_st,
        recv_ptr,
        recv_field_count as u32,
        labels::LL_RTTI_TAG_PTR,
    )?;
    let i32_ty = cg.context.i32_type();
    let tag_loaded = cg
        .mcg
        .builder
        .build_load(i32_ty, tag_ptr, labels::LL_RTTI_TAG_LOAD)?;
    range_md::attach_tag_range(cg.context, tag_loaded, cg.hir.types.len() as u64);
    invariant_md::attach_to_load_value(cg.context, tag_loaded);
    let tag = tag_loaded.into_int_value();

    let accept = collect_descendants(cg, against);
    let mut result: Option<IntValue<'ctx>> = None;
    for id in accept {
        let cmp = cg.mcg.builder.build_int_compare(
            IntPredicate::EQ,
            tag,
            i32_ty.const_int(id.0 as u64, false),
            labels::LL_RTTI_IS_CHECK,
        )?;
        result = Some(match result {
            None => cmp,
            Some(prev) => cg
                .mcg
                .builder
                .build_or(prev, cmp, labels::LL_RTTI_IS_CHECK)?,
        });
    }
    let mut bool_result = result.unwrap_or_else(|| cg.context.bool_type().const_int(0, false));
    if negated {
        let one = cg.context.bool_type().const_int(1, false);
        bool_result = cg
            .mcg
            .builder
            .build_xor(bool_result, one, labels::LL_RTTI_IS_CHECK)?;
    }
    Ok(bool_result.into())
}

/// Peel pointer / arena / nullable wrappers off a HIR type and
/// return the underlying `User(TypeId)` if any.
///
/// Delegates pointer-wrapper stripping to
/// `HirType::peel_to_addressable_root` (the unified shared
/// helper); `Nullable` recursion is handled here because that
/// variant is a value-level option, not a memory indirection,
/// and `peel_to_addressable_root` deliberately leaves it intact.
fn peel_class_id(ty: &HirType) -> Option<TypeId> {
    match ty.peel_to_addressable_root() {
        HirType::User(id) => Some(*id),
        HirType::Nullable(inner) => peel_class_id(inner),
        _ => None,
    }
}

/// Static descendant set: every class whose `base` chain reaches
/// `target` (inclusive of `target` itself). Walked from
/// `cg.indices.class_bases`. Linear in the total number of classes
/// times the average inheritance depth — fine at codegen time.
fn collect_descendants<'ctx, 'hir>(cg: &ProgramCodegen<'ctx, 'hir>, target: TypeId) -> Vec<TypeId> {
    let mut out = vec![target];
    for (id, base_opt) in &cg.indices.class_bases {
        if *id == target {
            continue;
        }
        if reaches(cg, *id, target) {
            out.push(*id);
        }
        // Avoid an unused-warning when `base_opt` is `None` for some
        // entries — the loop relies on `reaches` to walk the chain.
        let _ = base_opt;
    }
    out
}

fn reaches<'ctx, 'hir>(cg: &ProgramCodegen<'ctx, 'hir>, start: TypeId, target: TypeId) -> bool {
    let mut cur = start;
    let mut depth = 0;
    while depth < axle_common::limits::MAX_INHERITANCE_DEPTH {
        depth += 1;
        match cg.indices.class_bases.get(&cur) {
            Some(Some(base)) if *base == target => return true,
            Some(Some(base)) => cur = *base,
            _ => return false,
        }
    }
    false
}
